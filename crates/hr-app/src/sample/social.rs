//! 编造的社保公积金示例数据（二期第 2 步工作包 S10）：缴费参数、参保信息、缴费基数，和"启用自动计算"。
//!
//! 顺序（开发方案第三章"先启用再建月份"）：参数 → 参保、基数 → 启用自动计算 → 建演示月份——
//! 启用之后示例月份里的 K / M / O / 大病 / P 由计算按基数和比例算出来，不再是手工格。
//! 写入走和服务层一模一样的路径（存储与服务分册 6.2）：在调用方的事务里直接调各用例的 `_in` 主体，
//! 时间取传入的 `at`、不读时钟。
//!
//! 幂等：一个键库里还有没作废的版本就不动（使用者自己存过的参数版本一律不碰）；一个人名下已经有
//! 参保（或基数）就整块不补。数值的口径写在各常量的注释里：昆明的公开数据当参考值（可信度见
//! `docs/phase2-step2/kunming-reference.md`），公积金比例和工伤单位费率是**编造的**——参考值里这两处
//! 是空的（各单位自主申报），示例里各取一个数并在说明文档里注明。

use hr_domain::dates::YearMonth;
use hr_domain::model::EmployeeId;
use hr_domain::pay_model::{
    EnrollStatus, PayMonth, SocialBase, SocialBaseId, SocialEnrollment, SocialEnrollmentId,
    SocialKind,
};
use hr_domain::pay_rule::{self, keys};
use hr_storage::StorageError;
use hr_storage::repo;
use rusqlite::Transaction;

use crate::pay::periods::Actor;
use crate::pay::rules::save_pay_rule_in;
use crate::pay::social::{
    enable_social_auto_in, save_enrollment_in, save_social_base_in, social_auto_status_in,
};
use crate::service::Context;

use super::SeedAfter;
use super::pay::fold;

/// 参保信息、缴费基数统一从这一个缴费月份起、一直有效（演示的两个月份都在它后面）。
/// 月中入职的邹三十例外：从入职那个月（编辑中的月份）起。
const ENROLL_FROM: &str = "2026-01";

/// 医保（含生育）和公积金 2026-09-01 起换新基数（云人社发〔2026〕8 号、昆明市住房公积金管理中心
/// 2026-09 通告，均已核对原文）：换挡之后的上下限用参考值的这一版。
const BOUNDS_SWITCH_MONTH: &str = "2026-09";

// ---------- 编造 / 参考的数值 ----------

/// 换挡之前（2025 年度）的社保基数上下限：上 21,789.00、下 4,357.00。
/// 只见于搜索摘要（昆明参考第 2 节），当测试数据用。
const BOUNDS_2025: &str = r#"{"upper":"21789.00","lower":"4357.00"}"#;
/// 2026 年度的社保基数上下限（参考值，`pay_rule::default_value` 同源）：上 22,017.00、下 4,403.00。
const BOUNDS_2026: &str = r#"{"upper":"22017.00","lower":"4403.00"}"#;
/// 换挡之前（2026 年初到 8 月底）的公积金上下限：上 32,470.00，一类 / 二类 / 三类区下限
/// 2,170.00 / 2,020.00 / 1,870.00（已核对原文，2025 年标准）。
const HPF_BOUNDS_2026_EARLY: &str =
    r#"{"upper":"32470.00","lower":"2170.00","lower_class2":"2020.00","lower_class3":"1870.00"}"#;
/// 2026-09 起的公积金上下限（参考值，同 `default_value`）：上 32,543.00，下限 2,270.00 / 2,120.00 / 1,970.00。
const HPF_BOUNDS_2026_LATE: &str =
    r#"{"upper":"32543.00","lower":"2270.00","lower_class2":"2120.00","lower_class3":"1970.00"}"#;

/// 公积金缴存比例：**编造的** 8%（单位和职工一致；参考值是空的——5%～12% 由单位自主申报，
/// 系统不预设，示例里取区间中段的一个数）。
const RATE_HPF_SAMPLE: &str = r#"{"rate":"0.08"}"#;
/// 工伤保险单位费率：**编造的** 0.9%（参考值是空的——行业基准费率 0.2%～1.9% 按单位行业定，
/// 示例里取区间内的一个数；个人不缴）。
const RATE_INJURY_SAMPLE: &str = r#"{"unit":"0.009","person":"0"}"#;

/// 按职级档推的缴费基数（元，`0` 结尾按"分"写）：年薪高的人天然高于上限，内退档正好是
/// 2026 年度上限，待岗档低于下限——各留一个截断的例子（开发方案第三章第 1、2 条）。
/// 档次的分法同 `pay.rs` 的年度薪酬：R9 取整到 30,000，R4 取整到 13,000，其余正好是年薪的十二分之一。
const BASE_BY_GRADE: &[(&str, i64)] = &[
    ("R11", 4_000_000), // 40,000.00 > 上限 22,017.00
    ("R9", 3_000_000),  // 30,000.00 > 上限
    ("R7", 2_500_000),  // 25,000.00 > 上限
    ("R5", 1_500_000),  // 15,000.00
    ("R4", 1_300_000),  // 13,000.00
    ("R3", 1_250_000),  // 12,500.00
    ("R2", 1_000_000),  // 10,000.00
    ("R1", 1_000_000),  // 10,000.00
];

/// 内退两个人（陶二十六、姜二十七）的基数：22,017.00，正好等于 2026 年度的上限（截断的边界值）。
/// 生活费（3,800.00 / 3,200.00）不够扣按这个基数算出的个人部分（约 4,029.75），每月记欠款。
const BASE_EARLY_RETIRED: i64 = 2_201_700;
/// 待岗的戚二十八：基数 4,000.00，低于 2026 年度下限 4,403.00 → 按下限算（开发方案第三章第 2 条的例子）。
const BASE_STANDBY: i64 = 400_000;

// ---------- 入口 ----------

/// 写演示用的社保参数（二期第 2 步开发方案 1.3）：费率、大病、档位各一版，基数上下限两版——
/// 换挡前（2025 年度 / 公积金年初）的旧数从工资规则同一生效月份起，2026-09 起换参考值的新数。
/// 每个月份按自己的生效月份取：演示的两个月份都在换挡之后，用 2026 年的数。
///
/// [`super::pay::demo_rules`] 已经把不带 `social.` 前缀的键写完（它跳过社保键）；这里对每个键，
/// 库里还有没作废的版本就不动（使用者自己存过的不碰）。返回这次填上的键（记进补缺结果）。
pub(super) fn demo_rules_in(
    tx: &Transaction<'_>,
    actor: &Actor<'_>,
    this_month: PayMonth,
) -> Result<Vec<&'static str>, StorageError> {
    let rules_from = this_month
        .0
        .index()
        .checked_sub(24)
        .and_then(YearMonth::from_index)
        .ok_or_else(|| {
            StorageError::Invalid("示例月份太早，社保参数的生效月份放不下".to_string())
        })?;
    let switch_from = YearMonth::parse(BOUNDS_SWITCH_MONTH)
        .ok_or_else(|| StorageError::Invalid("换挡月份认不出来".to_string()))?;
    let stored = repo::pay::pay_rules(tx)?;
    let mut filled: Vec<&'static str> = Vec::new();
    // 一条（键，生效月份，值）：基数上下限的两个键各两版，其余各一版
    let mut versions: Vec<(&'static str, YearMonth, String)> = Vec::new();
    for spec in pay_rule::RULES {
        if !spec.key.starts_with(keys::SOCIAL_PREFIX) {
            continue;
        }
        // 幂等：库里这个键还有没作废的版本就整套不补
        if stored
            .iter()
            .any(|rule| rule.rule_key == spec.key && !rule.voided)
        {
            continue;
        }
        match spec.key {
            // 基数上下限：换挡前的旧数在前，2026-09 起的参考值在后（制造"跨 9 月基数不同"的参数基础；
            // 演示月份里没有换挡之前的月份，见说明文档"没做的"一节）
            keys::BASE_BOUNDS => {
                versions.push((spec.key, rules_from, BOUNDS_2025.to_string()));
                versions.push((spec.key, switch_from, BOUNDS_2026.to_string()));
            }
            keys::HPF_BOUNDS => {
                versions.push((spec.key, rules_from, HPF_BOUNDS_2026_EARLY.to_string()));
                versions.push((spec.key, switch_from, HPF_BOUNDS_2026_LATE.to_string()));
            }
            // 公积金比例、工伤单位费率：参考值是空的，示例里各编一个数（见常量注释）
            keys::RATE_HPF => versions.push((spec.key, rules_from, RATE_HPF_SAMPLE.to_string())),
            keys::RATE_INJURY => {
                versions.push((spec.key, rules_from, RATE_INJURY_SAMPLE.to_string()))
            }
            _ => {
                let value = pay_rule::default_value(spec.key).ok_or_else(|| {
                    StorageError::Invalid(format!(
                        "参数「{}」没有参考值，示例数据不知道填什么",
                        spec.label
                    ))
                })?;
                versions.push((spec.key, rules_from, value.to_string()));
            }
        }
        filled.push(spec.key);
    }
    for (key, from, value) in versions {
        save_pay_rule_in(tx, actor, key, from, &value, "示例数据").map_err(fold)?;
    }
    Ok(filled)
}

/// 启用社保公积金自动计算（开发方案第三章"先启用再建月份"）：建演示月份之前调——这时库里还没有
/// 演示月份，五个项目从手工项切成公式项、没有任何手工格要转。已经启用过的库什么都不做（幂等；
/// 也因此两次补缺、重复生成都不报错）。
pub(super) fn enable_auto_in(
    tx: &Transaction<'_>,
    ctx: &Context,
    actor: &Actor<'_>,
) -> Result<(), StorageError> {
    if social_auto_status_in(tx).map_err(fold)?.enabled {
        return Ok(());
    }
    enable_social_auto_in(tx, ctx, actor).map_err(fold)?;
    Ok(())
}

/// 给示例员工登记参保信息和缴费基数（开发方案第三章第 1～4 条）：在册的每个人（含内退、待岗、
/// 月中入职、当月离职的；退休、离职、已作废的不进工资名单，不登记）六个险种各一段参保，
/// 各险种基数按职级档推的整数。
///
/// 特意保留的例子：
/// - 卜四八（E2020028）：养老、失业是"其他单位缴"——K / M 不出数，L / N 照旧手工给数（第 3 条）；
/// - 何二二（E2024030）：公积金"不缴"——P 不出数（第 4 条）；
/// - 戚二十八（E2020031，待岗）：基数 4,000.00 低于下限，按下限算（第 2 条）；
/// - 陶二十六、姜二十七（内退）：基数正好是上限，生活费不够扣、每月记欠款（第 5 条）。
///
/// 幂等：这个人名下已经有参保（或基数）就整块不补——使用者自己登记过的段一律不动。
pub(super) fn demo_members_in(
    tx: &Transaction<'_>,
    actor: &Actor<'_>,
    this_month: PayMonth,
) -> Result<(), StorageError> {
    let enroll_from = YearMonth::parse(ENROLL_FROM)
        .ok_or_else(|| StorageError::Invalid("参保起始月份认不出来".to_string()))?;
    for (seed, after) in super::everyone() {
        // 退休、离职、已作废的人不进工资名单：不参保、不缴
        if matches!(
            after,
            Some(SeedAfter::Retired(_)) | Some(SeedAfter::Left(_)) | Some(SeedAfter::Voided)
        ) {
            continue;
        }
        let (employee_no, _) = super::pay::seed_identity(seed, after, this_month);
        let employee = employee_id_by_no(tx, &employee_no)?;
        // 幂等：名下已经有参保（或基数）的人整块跳过——补缺不碰使用者登记过的数据
        if !repo::social::social_enrollments(tx, Some(employee), false)?.is_empty() {
            continue;
        }
        if !repo::social::social_bases(tx, Some(employee), false)?.is_empty() {
            continue;
        }
        // 月中入职的从入职那个月起，其余从统一的起始月份起
        let start = match after {
            Some(SeedAfter::JoinsThisMonth) => this_month.0,
            _ => enroll_from,
        };
        let base = base_cents_for(seed.grade, after);
        for kind in SocialKind::ALL {
            let status = match (employee_no.as_str(), kind) {
                // 卜四八：养老、失业由别的单位代缴（本单位 K / M 不出数，L / N 照旧手工）
                ("E2020028", SocialKind::Pension) | ("E2020028", SocialKind::Unemployment) => {
                    EnrollStatus::OtherUnit
                }
                // 何二二：公积金不缴（P 不出数）
                ("E2024030", SocialKind::Hpf) => EnrollStatus::None,
                _ => EnrollStatus::Own,
            };
            let mut enrollment = SocialEnrollment {
                id: SocialEnrollmentId(0),
                employee_id: employee,
                kind,
                status,
                start_month: start,
                end_month: None,
                note: String::from("示例数据"),
                voided: false,
            };
            save_enrollment_in(tx, actor, &mut enrollment).map_err(fold)?;
            let mut base_row = SocialBase {
                id: SocialBaseId(0),
                employee_id: employee,
                kind,
                base_cents: base,
                start_month: start,
                end_month: None,
                note: String::from("示例数据"),
                voided: false,
            };
            save_social_base_in(tx, actor, &mut base_row).map_err(fold)?;
        }
    }
    Ok(())
}

/// 按身份和职级取基数：内退档、待岗档按身份，其余按职级（见 [`BASE_BY_GRADE`] 等常量的注释）。
fn base_cents_for(grade: &str, after: Option<&SeedAfter>) -> i64 {
    match after {
        Some(SeedAfter::EarlyRetired(..)) => BASE_EARLY_RETIRED,
        Some(SeedAfter::StandbyFromLastMonth) => BASE_STANDBY,
        _ => BASE_BY_GRADE
            .iter()
            .find(|(found, _)| *found == grade)
            .map(|(_, cents)| *cents)
            .unwrap_or_else(|| panic!("示例员工的职级 {grade} 没有对应的缴费基数档")),
    }
}

/// 按工号找示例员工的编号（含已作废的也找得到，报错更清楚）。`pay.rs` 的同名函数转公给兄弟模块用。
fn employee_id_by_no(
    conn: &rusqlite::Connection,
    employee_no: &str,
) -> Result<EmployeeId, StorageError> {
    super::pay::employee_id_by_no(conn, employee_no)
}
