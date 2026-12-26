//! WP14 的验收：工资规则与工资项目的用例（`hr_app::pay::rules`；二期开发方案 4.3 的 WP14、存储与服务分册 7.2）。
//!
//! 真的开一个数据文件、真的走 `HrService` 上的用例。员工档案、薪酬标准、参数用 `hr-storage` 的仓储函数直接写进同一个数据文件
//! （编造的数据）；要放到"修改 / 停用 / 作废"路上的那一版参数、那一个项目，有的也用仓储函数先写进去；库里被改坏的样子
//! （预置项目被直接改成停用）也是直接改库造出来的。人名、工号、身份证号全部编造（"测试甲"……、不存在的地址码 `000000`）。
//! 每个测试用自己的临时目录（系统临时目录下带进程号的本项目专属目录），测完清理。
//!
//! 页面上"现行的一版"按**今天**所在的月份取（服务层的 `Context::load` 读时钟），所以涉及它的断言用"今天往前推几个月、
//! 往后推几个月"的月份，不写死年份；只和版本之间先后有关的断言另外用固定的月份。按归期取值的细节（工资月份和税款所属期）
//! 在 `rules.rs` 的单元测试里对着固定的日期测。
//!
//! 存储与服务分册 7.2 列的九个用例名：前八个在这里同名。第九个 `an_export_header_is_saved_and_an_empty_one_falls_back_to_the_name`
//! 的后半句（导出时空着用名称）是导出用例的事（WP37 的 `export_payroll`，写这个测试的时候还没有），这里只测前半句，
//! 名字写成 `an_export_header_is_saved_as_given_and_an_empty_one_stays_empty`。

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};

use hr_app::pay::rules::{FIELD_FORMULA, FIELD_NAME, FIELD_STATUS};
use hr_app::pay::view::PayRuleView;
use hr_app::{AppError, HrService};
use hr_domain::civil::Date;
use hr_domain::clock;
use hr_domain::dates::YearMonth;
use hr_domain::model::codes;
use hr_domain::model::{AuditEntry, Employee, EmployeeId, EmployeeInput, ItemStatus};
use hr_domain::pay_model::codes::pay_item;
use hr_domain::pay_model::{
    PayFormula, PayItem, PayItemId, PayItemKind, PayMethod, PayMonth, PayRule, PayRuleId,
    PaySource, RoundMethod, Rounding, SalaryStandard, SalaryStandardId, StandardSource,
    TaxAttribute, check_item_attrs,
};
use hr_domain::pay_rule;
use hr_domain::pay_rule::keys;
use hr_domain::{DomainError, money};
use hr_storage::repo;
use rusqlite::Connection;

/// 服务层的操作人（预置、日志里记的名字）。
const BY: &str = "测试用户";
/// 直接写库时用的时间。
const AT: &str = "2027-03-01 09:00:00";
/// 新建的自定义项目在测试里的显示顺序（预置的 25 个项目是 0～24）。
const CUSTOM_ORDER: u32 = 60;

/// 给编造的身份证号编流水号，保证两个人不一样。
static ID_SEQUENCE: AtomicU32 = AtomicU32::new(1);

fn day(text: &str) -> Date {
    hr_domain::dates::parse_day(text, "date").expect("测试日期有效")
}

fn ym(text: &str) -> YearMonth {
    YearMonth::parse(text).expect("测试月份有效")
}

fn pay(text: &str) -> PayMonth {
    PayMonth::parse(text).expect("测试工资月份有效")
}

/// 今天所在的月份。
fn this_month() -> YearMonth {
    PayMonth::of(clock::today()).0
}

/// 今天往前的第 `count` 个月（`count` 是 0 就是今天所在的月）。
fn months_ago(count: u32) -> YearMonth {
    (0..count).fold(this_month(), |month, _| {
        month.previous().expect("往前推得出来")
    })
}

/// 今天往后的第 `count` 个月。
fn months_ahead(count: u32) -> YearMonth {
    (0..count).fold(this_month(), |month, _| {
        YearMonth::from_index(month.index() + 1).expect("往后推得出来")
    })
}

/// 用例被拒时给使用者看的那句话：服务层自己给的一句（`Message`），或者领域层那句原样带出来的（`Domain`）。
fn message_of(error: AppError) -> String {
    match error {
        AppError::Message(text) => text,
        AppError::Domain(error) => error.message,
        other => panic!("应当是给使用者看的一句话，实际是 {other:?}"),
    }
}

/// 领域层那句原话带出来的错误（`AppError::Domain`），连字段一起比。
fn domain_of(error: AppError) -> DomainError {
    match error {
        AppError::Domain(error) => error,
        other => panic!("应当是领域层的原话，实际是 {other:?}"),
    }
}

/// 用例按字段报回的问题（`Issues`）里的全部错误。
fn issues_of(error: AppError) -> Vec<DomainError> {
    match error {
        AppError::Issues(issues) => issues.errors,
        other => panic!("应当是按字段报回的问题，实际是 {other:?}"),
    }
}

/// 用例按字段报回的那一条问题（`Issues` 里只有一条）。
fn the_issue(error: AppError) -> DomainError {
    let mut errors = issues_of(error);
    assert_eq!(errors.len(), 1, "应当只有一条问题，实际是 {errors:?}");
    errors.remove(0)
}

// ---------- 夹具 ----------

/// 测试专用的临时数据目录，测完整个删掉。
struct TempDir(PathBuf);

impl TempDir {
    fn new(tag: &str) -> Self {
        let dir =
            std::env::temp_dir().join(format!("hr_sys_app_pay_rules_{tag}_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        Self(dir)
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// 一个打开着的服务和它的数据目录。第一次打开会预置字典和 25 个工资项目；测试数据直接写进同一个数据文件，用例走服务层。
// 字段按这个顺序声明：Rust 按声明顺序释放字段，服务（连同它打开的连接）先关掉，临时目录才删得掉（Windows 上文件被占用着删不了）。
struct Fixture {
    service: Arc<HrService>,
    _dir: TempDir,
}

impl Fixture {
    fn new(tag: &str) -> Self {
        let dir = TempDir::new(tag);
        let (service, _) = HrService::open(dir.path(), BY).expect("打开数据文件");
        Self { service, _dir: dir }
    }

    /// 另开一个到同一个数据文件的连接，交给仓储函数写测试数据或读库核对；用完就关掉，
    /// 不在服务层做事的时候占着它。
    fn raw<T>(&self, work: impl FnOnce(&Connection) -> T) -> T {
        let conn = Connection::open(self.service.database_path()).expect("直接打开数据文件");
        conn.pragma_update(None, "foreign_keys", "ON")
            .expect("打开外键检查");
        work(&conn)
    }

    /// 登记一个人：最初入职日期和进入本公司时间都是 2015-07-01，在岗，没有部门。身份证号用不存在的地址码，全部编造。
    fn employee_in(&self, employee_no: &str, name: &str) -> EmployeeId {
        let sequence = ID_SEQUENCE.fetch_add(1, Ordering::Relaxed);
        self.raw(|conn| {
            let input = EmployeeInput {
                employee_no: employee_no.to_string(),
                name: name.to_string(),
                id_number: format!("00000020150701{sequence:04}"),
                company_entry_date: Some(day("2015-07-01")),
                first_entry_date: Some(day("2015-07-01")),
                employment_status: codes::status::ON_DUTY.to_string(),
                ..EmployeeInput::default()
            };
            let mut employee = Employee::new(input);
            repo::employee::insert_employee(conn, &mut employee, AT, BY).expect("写员工");
            employee.id
        })
    }

    /// 直接往库里写一段薪酬标准（年薪制、一直有效），金额以元为单位给。
    fn standard_in(&self, employee: EmployeeId, from: &str, amount: &str) -> SalaryStandardId {
        let mut standard = SalaryStandard {
            id: SalaryStandardId(0),
            employee_id: employee,
            method: PayMethod::Annual,
            effective_from: ym(from),
            effective_to: None,
            amount_cents: money::parse_cents(amount)
                .expect("金额写法有效")
                .expect("不是空金额"),
            source: StandardSource::Manual,
            note: String::new(),
            voided: false,
        };
        self.raw(|conn| {
            repo::pay::insert_salary_standard(conn, &mut standard, AT, BY).expect("写薪酬标准");
        });
        standard.id
    }

    /// 把计算要用的参数按参考值各登一版（没有参考值的不登）。
    fn seed_rules(&self, effective: &str) {
        self.raw(|conn| {
            for spec in pay_rule::RULES {
                if let Some(value) = pay_rule::default_value(spec.key)
                    && !value.is_empty()
                {
                    let mut rule = PayRule {
                        id: PayRuleId(0),
                        rule_key: spec.key.to_string(),
                        effective_from: ym(effective),
                        value_text: value.to_string(),
                        note: String::new(),
                        voided: false,
                    };
                    repo::pay::insert_pay_rule(conn, &mut rule, AT, BY).expect("写参数");
                }
            }
        });
    }

    /// 库里全部参数版本（含作废的），按键、生效月份、编号排列。
    fn library(&self) -> Vec<PayRule> {
        self.raw(|conn| repo::pay::pay_rules(conn).expect("读参数"))
    }

    /// 某个键在库里的全部版本（含作废的），按生效月份排列。
    fn versions_in_library(&self, key: &str) -> Vec<PayRule> {
        self.library()
            .into_iter()
            .filter(|rule| rule.rule_key == key)
            .collect()
    }

    /// 工资规则页面上某个键的那一条。
    fn view(&self, key: &str) -> PayRuleView {
        self.service
            .pay_rules()
            .expect("取工资规则页面")
            .into_iter()
            .find(|view| view.key == key)
            .unwrap_or_else(|| panic!("页面上应当有 {key}"))
    }

    /// 走服务层保存一版参数。
    fn save_rule(&self, key: &str, from: &str, value: &str, note: &str) {
        self.service
            .save_pay_rule(key, ym(from), value, note)
            .expect("保存参数");
    }

    /// 服务层给出的全部工资项目（含停用的），按显示顺序。
    fn items(&self) -> Vec<PayItem> {
        self.service.pay_items().expect("取工资项目")
    }

    /// 某个编码的项目（停用的也取得到）；没有就 panic。
    fn item(&self, code: &str) -> PayItem {
        self.items()
            .into_iter()
            .find(|item| item.code == code)
            .unwrap_or_else(|| panic!("没有工资项目 {code}"))
    }

    /// 直接从库里按编码读一个项目（不经服务层，用来核对服务层写进去的）。
    fn item_in_library(&self, code: &str) -> Option<PayItem> {
        self.raw(|conn| {
            repo::pay::pay_items(conn)
                .expect("读工资项目")
                .into_iter()
                .find(|item| item.code == code)
        })
    }

    /// 一个还没保存的新项目（编号 0、编码留空）：四个属性都不勾、计税"与计税无关"、到分、不导出、启用。
    fn draft(&self, name: &str, kind: PayItemKind, source: PaySource) -> PayItem {
        PayItem {
            id: PayItemId(0),
            code: String::new(),
            name: name.to_string(),
            kind,
            source,
            formula: None,
            in_gross: false,
            in_social_total: false,
            tax_attribute: TaxAttribute::None,
            in_union_base: false,
            rounding: Rounding::Cent,
            export_column: String::new(),
            export_header: String::new(),
            sort_order: CUSTOM_ORDER,
            status: ItemStatus::Active,
            builtin: false,
            note: String::new(),
        }
    }

    /// 直接往库里写一个自定义的手工项目（不经服务层，用来摆好"编码占号"的样子）。
    fn custom_in_library(&self, code: &str, status: ItemStatus) {
        let mut item = self.draft("库里的自定义项目", PayItemKind::Earning, PaySource::Manual);
        item.code = code.to_string();
        item.status = status;
        self.raw(|conn| {
            repo::pay::insert_pay_item(conn, &mut item, AT, BY).expect("写工资项目");
        });
    }

    /// 库里被改坏的样子：预置的「应发工资」被直接改成停用（服务层不允许这样做，只能直接改库）。
    fn stop_gross_in_library(&self) {
        self.raw(|conn| {
            let mut gross = repo::pay::pay_items(conn)
                .expect("读工资项目")
                .into_iter()
                .find(|item| item.code == pay_item::GROSS_PAY)
                .expect("有预置的应发工资");
            gross.status = ItemStatus::Inactive;
            repo::pay::update_pay_item(conn, &gross, AT, BY).expect("直接改成停用");
        });
    }

    /// 直接往库里写一个带公式槽的自定义项目（不经服务层：正常情况下公式槽都被预置项目占着，服务层不让新增）。
    fn formula_holder_in_library(
        &self,
        code: &str,
        name: &str,
        formula: PayFormula,
        status: ItemStatus,
    ) {
        let mut item = self.draft(name, PayItemKind::Subtotal, PaySource::Formula);
        item.code = code.to_string();
        item.formula = Some(formula);
        item.status = status;
        self.raw(|conn| {
            repo::pay::insert_pay_item(conn, &mut item, AT, BY).expect("写工资项目");
        });
    }

    /// 走服务层保存一个工资项目，返回是不是新增。
    fn save(&self, item: &mut PayItem) -> bool {
        self.service.save_pay_item(item).expect("保存工资项目")
    }

    /// 工资表页面的项目清单：(编码, 列名)，按显示顺序。
    fn columns(&self, month: &str) -> Vec<(String, String)> {
        self.service
            .payroll(pay(month))
            .expect("取工资表页面数据")
            .items
            .into_iter()
            .map(|item| (item.code, item.name))
            .collect()
    }

    /// 操作日志里某类对象的记录（不分操作类型），新的在前。
    fn log_of(&self, entity_type: &str) -> Vec<AuditEntry> {
        self.raw(|conn| {
            repo::system::audit_log(conn, None, 1000)
                .expect("读操作日志")
                .into_iter()
                .filter(|entry| entry.entity_type == entity_type)
                .collect()
        })
    }

    /// 操作日志里某种操作、某类对象的记录，新的在前。
    fn audit(&self, action: &str, entity_type: &str) -> Vec<AuditEntry> {
        self.log_of(entity_type)
            .into_iter()
            .filter(|entry| entry.action == action)
            .collect()
    }
}

// ---------- 参数：非法值 ----------

/// 保存非法值被拒：键没登记过、比例超出范围、选项不在清单里、发薪日不是 1～31、金额是负数、预扣率表最后一级有上限……
/// 每一条的字段和文字都和领域层 `validate_rule` 报的一字不差（服务层不另写一句）；被拒时什么都不写、不记日志。
#[test]
fn invalid_values_are_refused_with_the_domain_message() {
    let f = Fixture::new("invalid");
    // 最后一级却有上限的预扣率表
    let capped_table = r#"[{"up_to":"300000.00","rate":"0.1","quick_deduction":"0.00"}]"#;
    let cases: &[(&str, &str)] = &[
        (keys::FIXED_RATIO, "1.5"),
        (keys::FIXED_RATIO, "-0.1"),
        (keys::FIXED_RATIO, "0.12345"),
        (keys::FIXED_RATIO, "百分之四十"),
        (keys::CLOSE_CHANGE_RATIO, "1.01"),
        (keys::UNION_BASE, "maybe"),
        (keys::PRORATION_BASIS, "按天"),
        (keys::UNION_ROUND_FEE, "yuan:sometimes"),
        (keys::PAY_DAY, "32"),
        (keys::PAY_DAY, "15.5"),
        (keys::PAY_DAY, ""),
        (keys::PAY_MONTH_LAG, "2"),
        (keys::MONTH_PAID_DAYS, "0"),
        (keys::BASIC_DEDUCTION, "五千"),
        (keys::BASIC_DEDUCTION, "-1.00"),
        (keys::WITHHOLDING_TABLE, capped_table),
        (keys::WITHHOLDING_TABLE, "不是 JSON"),
        (keys::DEDUCTION_STANDARDS, "[]"),
        (keys::HOLIDAYS, r#"["2027-13-40"]"#),
        ("pay.no_such_key", "0.40"),
    ];
    for (key, value) in cases {
        let expected = pay_rule::validate_rule(key, value).expect_err("领域层应当拒绝");
        let actual = domain_of(
            f.service
                .save_pay_rule(key, ym("2026-01"), value, "测试")
                .expect_err("服务层应当拒绝"),
        );
        assert_eq!(actual, expected, "{key} = {value}");
    }
    assert!(f.library().is_empty(), "被拒时什么都不写");
    assert!(
        f.log_of(codes::entity::PAY_RULE).is_empty(),
        "被拒时不记日志"
    );
    assert!(f.view(keys::FIXED_RATIO).current.is_none());
}

// ---------- 参数：保存、覆盖 ----------

/// 同键同生效月份再保存是覆盖：还是一版、编号不变、值和说明换成新的；值两边的空白不算（存下去的就是校验认的那一份）；
/// 另一个月份是另一版，页面上新的在前。每次保存记一条日志，不写值。
#[test]
fn saving_the_same_key_and_month_overwrites() {
    let f = Fixture::new("overwrite");
    f.save_rule(keys::FIXED_RATIO, "2026-01", "  0.40 ", "  按现行工资表  ");
    let first = f.view(keys::FIXED_RATIO);
    assert_eq!(first.versions.len(), 1, "第一次保存是一版");
    let first_version = first.versions[0].clone();
    assert_eq!(first_version.value_text, "0.40");
    assert_eq!(first_version.note, "按现行工资表");
    assert!(!first_version.voided);
    assert_eq!(
        f.versions_in_library(keys::FIXED_RATIO),
        vec![first_version.clone()],
        "库里也是这一版"
    );

    f.save_rule(keys::FIXED_RATIO, "2026-01", "0.45", "调整");
    let again = f.view(keys::FIXED_RATIO);
    assert_eq!(again.versions.len(), 1, "同键同月份还是只有一版");
    assert_eq!(
        again.versions[0].id, first_version.id,
        "是同一版（编号不变）"
    );
    assert_eq!(again.versions[0].value_text, "0.45");
    assert_eq!(again.versions[0].note, "调整");
    assert_eq!(f.versions_in_library(keys::FIXED_RATIO).len(), 1);
    assert!(again.voided.is_empty(), "覆盖不是作废再加一版");

    f.save_rule(keys::FIXED_RATIO, "2026-07", "0.50", "");
    let both = f.view(keys::FIXED_RATIO);
    assert_eq!(
        both.versions
            .iter()
            .map(|rule| rule.effective_from)
            .collect::<Vec<_>>(),
        [ym("2026-07"), ym("2026-01")],
        "没作废的新在前"
    );
    assert_eq!(both.versions[0].note, "");

    let log = f.audit(codes::audit::PARAMETER, codes::entity::PAY_RULE);
    let summaries: Vec<&str> = log.iter().map(|entry| entry.summary.as_str()).collect();
    assert_eq!(
        summaries,
        [
            "设置「固定工资比例」：自 2026-07 起",
            "设置「固定工资比例」：自 2026-01 起",
            "设置「固定工资比例」：自 2026-01 起",
        ],
        "每次保存一条，新的在前"
    );
    for entry in &log {
        assert_eq!(entry.entity_id, keys::FIXED_RATIO, "对象编号是键");
        assert_eq!(entry.actor, BY);
        assert!(entry.changed_fields.is_empty());
    }
}

// ---------- 参数：作废 ----------

/// 作废一版后取值回到前一版：作废的记录还在（只标了作废），页面上它挪到"已作废"里，日志带着原因；作废之后同键同月份
/// 可以再存一版（库里的唯一约束只算没作废的）。原因空着被拒、重复作废被拒。
#[test]
fn voiding_a_version_falls_back_to_the_previous_one() {
    let f = Fixture::new("void");
    f.save_rule(keys::FIXED_RATIO, "2026-01", "0.30", "");
    f.save_rule(keys::FIXED_RATIO, "2026-06", "0.45", "");
    // 每个月只存了一版：库里的第一版是 1 月的，第二版是 6 月的
    let (january, june) = {
        let versions = f.versions_in_library(keys::FIXED_RATIO);
        (versions[0].id, versions[1].id)
    };
    let effective_at = |month: &str| {
        pay_rule::effective(&f.library(), keys::FIXED_RATIO, ym(month))
            .map(|rule| (rule.id, rule.value_text.clone()))
    };
    assert_eq!(effective_at("2026-03"), Some((january, "0.30".to_string())));
    assert_eq!(effective_at("2026-08"), Some((june, "0.45".to_string())));
    assert_eq!(effective_at("2025-12"), None, "生效之前没有版本");

    // 原因空着被拒：什么都不动
    assert_eq!(
        message_of(
            f.service
                .void_pay_rule(june, "   ")
                .expect_err("原因空着被拒")
        ),
        "作废工资规则的一版参数要填写原因，原因会记进操作日志"
    );
    // 被拒的作废不记日志：日志里还是前面两次保存的那两条
    assert!(
        f.audit(codes::audit::VOID, codes::entity::PAY_RULE)
            .is_empty()
    );
    assert_eq!(f.log_of(codes::entity::PAY_RULE).len(), 2);
    assert_eq!(effective_at("2026-08"), Some((june, "0.45".to_string())));

    f.service.void_pay_rule(june, "  登记错了  ").expect("作废");
    assert_eq!(
        effective_at("2026-08"),
        Some((january, "0.30".to_string())),
        "回到前一版"
    );
    // 不物理删除：作废的那一版还在库里，只是标了作废
    let all = f.versions_in_library(keys::FIXED_RATIO);
    assert_eq!(all.len(), 2);
    assert_eq!(all.iter().filter(|rule| rule.voided).count(), 1);
    assert_eq!(all[0].id, january);
    assert!(!all[0].voided);
    assert_eq!(all[1].id, june);
    assert!(all[1].voided);
    let view = f.view(keys::FIXED_RATIO);
    assert_eq!(
        view.versions.iter().map(|rule| rule.id).collect::<Vec<_>>(),
        vec![january]
    );
    assert_eq!(
        view.voided.iter().map(|rule| rule.id).collect::<Vec<_>>(),
        vec![june]
    );
    assert_eq!(view.voided[0].value_text, "0.45", "作废的版本原样留着");

    // 重复作废被拒
    assert_eq!(
        message_of(
            f.service
                .void_pay_rule(june, "再作废一次")
                .expect_err("已经作废")
        ),
        "这版参数已经作废"
    );

    let log = f.audit(codes::audit::VOID, codes::entity::PAY_RULE);
    assert_eq!(log.len(), 1);
    assert_eq!(log[0].entity_id, keys::FIXED_RATIO);
    assert_eq!(log[0].actor, BY);
    assert_eq!(
        log[0].summary,
        "作废「固定工资比例」自 2026-06 起的那一版；原因：登记错了"
    );

    // 作废之后同键同月份可以再存：是新的一版（编号不同），作废的那一版照旧留着
    f.save_rule(keys::FIXED_RATIO, "2026-06", "0.48", "重登");
    let again = f.versions_in_library(keys::FIXED_RATIO);
    assert_eq!(again.len(), 3);
    assert_ne!(again[2].id, june);
    assert!(!again[2].voided);
    assert_eq!(
        effective_at("2026-08"),
        Some((again[2].id, "0.48".to_string()))
    );
    let view = f.view(keys::FIXED_RATIO);
    assert_eq!(view.versions.len(), 2);
    assert_eq!(view.voided.len(), 1);
}

/// 页面上"现行的一版"跟着作废变回去：现行的一版是生效月份不晚于今天的最新一版（月份相对今天写，不依赖跑测试的日期）。
#[test]
fn the_current_version_on_the_page_moves_back_after_voiding() {
    let f = Fixture::new("current");
    let (old, latest, future) = (months_ago(2), months_ago(1), months_ahead(1));
    f.save_rule(keys::FIXED_RATIO, &old.display(), "0.30", "");
    f.save_rule(keys::FIXED_RATIO, &latest.display(), "0.45", "");
    f.save_rule(keys::FIXED_RATIO, &future.display(), "0.50", "");
    let current = || {
        f.view(keys::FIXED_RATIO)
            .current
            .map(|rule| (rule.effective_from, rule.value_text))
    };
    assert_eq!(
        current(),
        Some((latest, "0.45".to_string())),
        "生效月份不晚于今天的最新一版；以后才生效的不算"
    );
    let latest_id = f.view(keys::FIXED_RATIO).current.expect("有现行的一版").id;

    f.service
        .void_pay_rule(latest_id, "登记错了")
        .expect("作废");
    assert_eq!(current(), Some((old, "0.30".to_string())), "回到前一版");
}

// ---------- 参数：页面 ----------

/// 页面列出每个键：按登记清单的顺序，一条不少；名称、说明、归期、参考值都来自领域层的登记清单（发薪日两项和法定节假日
/// 没有参考值）；没存过的是"还没有设置"；存了之后没作废的新在前。
#[test]
fn pay_rules_lists_every_key_with_its_reference_versions_and_current() {
    let f = Fixture::new("list");
    let views = f.service.pay_rules().expect("取工资规则页面");
    assert_eq!(views.len(), pay_rule::RULES.len());
    for (view, spec) in views.iter().zip(pay_rule::RULES) {
        assert_eq!(view.key, spec.key);
        assert_eq!(view.label, spec.label);
        assert_eq!(view.description, spec.description);
        assert_eq!(view.scope, spec.scope.label());
        assert_eq!(
            view.reference.as_deref(),
            pay_rule::default_value(spec.key),
            "{}",
            spec.key
        );
        assert!(view.current.is_none(), "{} 还没有设置", spec.key);
        assert!(view.versions.is_empty() && view.voided.is_empty());
    }
    // 没有参考值的三个键
    for key in [keys::PAY_DAY, keys::PAY_MONTH_LAG, keys::HOLIDAYS] {
        assert!(f.view(key).reference.is_none(), "{key}");
    }
    assert_eq!(f.view(keys::FIXED_RATIO).reference.as_deref(), Some("0.40"));
    assert_eq!(
        f.view(keys::UNION_ROUND_BASE).reference.as_deref(),
        Some("ten_yuan:half_up")
    );
    assert_eq!(f.view(keys::WITHHOLDING_TABLE).scope, "税款所属期");
    assert_eq!(f.view(keys::UNION_RATIO).scope, "工资月份");

    let (last_month, next_month) = (months_ago(1), months_ahead(1));
    f.save_rule(keys::BASIC_DEDUCTION, &last_month.display(), "4800.00", "");
    f.save_rule(keys::BASIC_DEDUCTION, &next_month.display(), "5000.00", "");
    f.save_rule(
        keys::UNION_ROUND_FEE,
        &next_month.display(),
        "yuan:floor",
        "",
    );
    let views = f.service.pay_rules().expect("取工资规则页面");
    assert_eq!(views.len(), pay_rule::RULES.len(), "存的版本不改变条数");
    let deduction = f.view(keys::BASIC_DEDUCTION);
    assert_eq!(
        deduction
            .current
            .as_ref()
            .map(|rule| rule.value_text.as_str()),
        Some("4800.00"),
        "现行的一版是生效月份不晚于今天的最新一版"
    );
    assert_eq!(
        deduction
            .versions
            .iter()
            .map(|rule| rule.effective_from)
            .collect::<Vec<_>>(),
        [next_month, last_month],
        "新的在前"
    );
    assert!(f.view(keys::UNION_ROUND_FEE).current.is_none());
}

// ---------- 参数：日志 ----------

/// 日志不写值：比例、金额、预扣率表、扣除标准、节假日的值都不出现在摘要里（作废的日志也不写），摘要只有
/// "设置「名称」：自 ×× 起""作废「名称」自 ×× 起的那一版；原因：…"两种样子。
#[test]
fn the_log_never_contains_the_value() {
    let f = Fixture::new("log");
    let saved: &[(&str, &str)] = &[
        (keys::FIXED_RATIO, "0.4375"),
        (keys::BASIC_DEDUCTION, "5100.00"),
        (keys::WITHHOLDING_TABLE, pay_rule::WITHHOLDING_TABLE_JSON),
        (
            keys::DEDUCTION_STANDARDS,
            pay_rule::DEDUCTION_STANDARDS_JSON,
        ),
        (keys::HOLIDAYS, r#"["2027-01-01","2027-02-06"]"#),
    ];
    for (key, value) in saved {
        assert!(
            pay_rule::validate_rule(key, value).is_ok(),
            "{key} 的值本身是合法的：{value}"
        );
        f.save_rule(key, "2026-01", value, "依据测试文件");
    }
    f.service
        .void_pay_rule(f.view(keys::FIXED_RATIO).versions[0].id, "测试原因")
        .expect("作废");

    let log = f.log_of(codes::entity::PAY_RULE);
    let summaries: Vec<&str> = log.iter().map(|entry| entry.summary.as_str()).collect();
    assert_eq!(
        summaries,
        [
            "作废「固定工资比例」自 2026-01 起的那一版；原因：测试原因",
            "设置「法定节假日」：自 2026-01 起",
            "设置「专项附加扣除参考标准」：自 2026-01 起",
            "设置「预扣率表（工资薪金）」：自 2026-01 起",
            "设置「减除费用标准（每月）」：自 2026-01 起",
            "设置「固定工资比例」：自 2026-01 起",
        ]
    );
    // 值里的各种碎片都不该出现
    for entry in &log {
        for secret in [
            "0.4375",
            "5100.00",
            "36000.00",
            "0.03",
            "181920.00",
            "2000.00",
            "每个子女每月",
            "2027-01-01",
            "[",
            "{",
            "\"",
        ] {
            assert!(
                !entry.summary.contains(secret),
                "日志里出现了值「{secret}」：{}",
                entry.summary
            );
        }
        assert!(entry.changed_fields.is_empty());
        assert_eq!(entry.actor, BY);
    }
}

// ---------- 工资项目：停用 ----------

/// 停用带公式的项目被拒：预置的项目（程序依赖的）说明它是程序要用到的、不能停用，带不带公式都一样；库里被改坏、
/// 自定义项目占着公式槽而且启用时说"带公式的项目不能停用"。问题落在状态上，库里的不变，不记日志。
#[test]
fn an_item_with_a_formula_cannot_be_stopped() {
    let f = Fixture::new("stop");
    for code in [
        pay_item::FIXED_WAGE,
        pay_item::GROSS_PAY,
        pay_item::INCOME_TAX,
        // 不带公式的预置项目同样不能停用
        pay_item::ATTENDANCE_DEDUCTION,
    ] {
        let name = f.item(code).name;
        let mut item = f.item(code);
        item.status = ItemStatus::Inactive;
        let issue = the_issue(f.service.save_pay_item(&mut item).expect_err("停用被拒"));
        assert_eq!(issue.field, Some(FIELD_STATUS), "{code}");
        assert_eq!(
            issue.message,
            format!("「{name}」是程序要用到的项目，不能停用"),
            "{code}"
        );
        assert_eq!(f.item(code).status, ItemStatus::Active, "{code} 库里不变");
        assert_eq!(f.item(code).name, name);
    }
    assert!(
        f.log_of(codes::entity::PAY_ITEM).is_empty(),
        "被拒时不记日志"
    );

    // 库里被改坏的样子：预置的「应发工资」被直接改成停用，一个自定义项目占着它的公式槽、是启用的
    f.stop_gross_in_library();
    f.formula_holder_in_library(
        "custom_001",
        "测试应发",
        PayFormula::Gross,
        ItemStatus::Active,
    );
    let mut holder = f.item("custom_001");
    assert!(!holder.builtin, "自定义项目不是程序依赖的");
    holder.status = ItemStatus::Inactive;
    let issue = the_issue(
        f.service
            .save_pay_item(&mut holder)
            .expect_err("停用带公式的自定义项目被拒"),
    );
    assert_eq!(issue.field, Some(FIELD_STATUS));
    assert_eq!(issue.message, "带公式的项目不能停用");
    assert_eq!(f.item("custom_001").status, ItemStatus::Active);
    assert!(f.log_of(codes::entity::PAY_ITEM).is_empty());
}

// ---------- 工资项目：公式槽 ----------

/// 两个项目抢同一个公式槽被拒，并说成人话（说清是谁在用）：新增的、修改的都一样，被拒时什么都不写、不回填；
/// 被停用的项目占着的槽不算占（库里的唯一约束只算启用的）。
#[test]
fn two_items_cannot_share_a_formula() {
    let f = Fixture::new("formula");
    let mut newcomer = f.draft("测试应发", PayItemKind::Subtotal, PaySource::Formula);
    newcomer.formula = Some(PayFormula::Gross);
    let issue = the_issue(
        f.service
            .save_pay_item(&mut newcomer)
            .expect_err("抢公式被拒"),
    );
    assert_eq!(issue.field, Some(FIELD_FORMULA));
    assert_eq!(
        issue.message,
        "这个公式已经由「应发工资」在用，同一个公式只能有一个启用的项目"
    );
    assert!(
        newcomer.id.0 == 0 && newcomer.code.is_empty(),
        "被拒时不回填"
    );
    assert_eq!(f.items().len(), 25, "被拒时什么都不写");
    assert!(f.log_of(codes::entity::PAY_ITEM).is_empty());

    // 修改：把一个自定义的手工项目改成按公式算、抢「实发工资」的槽
    let mut manual = f.draft("交通补贴", PayItemKind::Earning, PaySource::Manual);
    assert!(f.save(&mut manual));
    let mut robbery = manual.clone();
    robbery.source = PaySource::Formula;
    robbery.formula = Some(PayFormula::NetPay);
    let issue = the_issue(
        f.service
            .save_pay_item(&mut robbery)
            .expect_err("修改时抢公式被拒"),
    );
    assert_eq!(issue.field, Some(FIELD_FORMULA));
    assert_eq!(
        issue.message,
        "这个公式已经由「实发工资」在用，同一个公式只能有一个启用的项目"
    );
    assert_eq!(f.item(&manual.code), manual, "库里原样");
    assert_eq!(f.log_of(codes::entity::PAY_ITEM).len(), 1, "被拒时不记日志");

    // 被停用的项目占着的槽不算占：库里被改坏的样子——预置的「应发工资」被直接改成停用，同一个槽另有一个停用的自定义项目
    f.stop_gross_in_library();
    f.formula_holder_in_library(
        "custom_009",
        "停用的应发",
        PayFormula::Gross,
        ItemStatus::Inactive,
    );
    let mut taker = f.draft("新的应发", PayItemKind::Subtotal, PaySource::Formula);
    taker.formula = Some(PayFormula::Gross);
    assert!(f.save(&mut taker), "停用的项目占着的槽不算占");
    assert_eq!(taker.code, "custom_010");
    assert_eq!(f.item(&taker.code).formula, Some(PayFormula::Gross));
}

// ---------- 工资项目：改名、改顺序 ----------

/// 改项目名称后工资表的列名跟着变；改顺序后列的先后跟着变；日志记"修改工资项目「…」"，对象编号是编码。
#[test]
fn renaming_an_item_renames_the_column_in_the_payroll_view() {
    let f = Fixture::new("rename");
    f.seed_rules("2026-01");
    let jia = f.employee_in("T0001", "测试甲");
    f.standard_in(jia, "2026-01", "180,000.00");
    f.service
        .create_period(pay("2027-01"), day("2027-01-15"), None)
        .expect("新建月份");
    f.service.calculate_payroll(pay("2027-01")).expect("计算");
    let before = f.columns("2027-01");
    assert_eq!(before.len(), 25);
    let position = before
        .iter()
        .position(|(code, _)| code == pay_item::VILLAGE_ALLOWANCE)
        .expect("有驻村补贴这一列");
    assert_eq!(
        before[position],
        (
            pay_item::VILLAGE_ALLOWANCE.to_string(),
            "驻村补贴".to_string()
        )
    );

    let mut item = f.item(pay_item::VILLAGE_ALLOWANCE);
    item.name = " 驻村工作补贴 ".to_string();
    assert!(!f.save(&mut item), "是修改");
    let after = f.columns("2027-01");
    assert_eq!(after.len(), before.len());
    assert_eq!(
        after[position],
        (
            pay_item::VILLAGE_ALLOWANCE.to_string(),
            "驻村工作补贴".to_string()
        ),
        "列名跟着变，位置不变"
    );
    assert!(after.iter().all(|(_, name)| name != "驻村补贴"));
    let view = f.service.payroll(pay("2027-01")).expect("取页面数据");
    assert_eq!(view.items[position].name, "驻村工作补贴");
    assert_eq!(view.items[position].id, item.id);

    // 改顺序：考勤扣款挪到最后
    let mut attendance = f.item(pay_item::ATTENDANCE_DEDUCTION);
    attendance.sort_order = 99;
    f.save(&mut attendance);
    let after = f.columns("2027-01");
    assert_eq!(
        after.last().map(|(code, _)| code.as_str()),
        Some(pay_item::ATTENDANCE_DEDUCTION),
        "工资表页面的列跟着挪"
    );
    assert_eq!(
        f.items().last().map(|item| item.code.as_str()),
        Some(pay_item::ATTENDANCE_DEDUCTION),
        "项目清单的顺序跟着变"
    );

    let log = f.audit(codes::audit::DICT_MAINTAIN, codes::entity::PAY_ITEM);
    let summaries: Vec<&str> = log.iter().map(|entry| entry.summary.as_str()).collect();
    assert_eq!(
        summaries,
        ["修改工资项目「考勤扣款」", "修改工资项目「驻村工作补贴」"]
    );
    assert_eq!(log[0].entity_id, pay_item::ATTENDANCE_DEDUCTION);
    assert_eq!(log[1].entity_id, pay_item::VILLAGE_ALLOWANCE);
    assert!(log.iter().all(|entry| entry.actor == BY));
}

// ---------- 工资项目：编码 ----------

/// 新增项目时编码留空由服务层起：`custom_001`、`custom_002`……；库里已有 `custom_007`（哪怕停用）时下一个是 `custom_008`；
/// 带了编码的原样用；编码里有大写字母、横线、空格被拒；和已有的重复被拒；保存后能按编码取到。
#[test]
fn a_new_item_without_a_code_gets_one_from_the_service() {
    let f = Fixture::new("custom");
    let mut first = f.draft("交通补贴", PayItemKind::Earning, PaySource::Manual);
    first.in_gross = true;
    first.tax_attribute = TaxAttribute::Taxable;
    first.rounding = Rounding::Yuan(RoundMethod::HalfUp);
    first.export_column = "X".to_string();
    first.note = " 测试用 ".to_string();
    assert!(f.save(&mut first));
    assert_eq!(first.code, "custom_001");
    assert!(first.id.0 > 0, "编号回填");
    assert!(!first.builtin, "新增的不是程序依赖的项目");
    assert_eq!(first.note, "测试用");
    // 保存后能按编码取到，各项属性和填的一样
    assert_eq!(f.item("custom_001"), first);
    assert_eq!(f.item_in_library("custom_001"), Some(first.clone()));
    assert_eq!(first.rounding, Rounding::Yuan(RoundMethod::HalfUp));
    assert_eq!(first.tax_attribute, TaxAttribute::Taxable);
    assert_eq!(first.sort_order, CUSTOM_ORDER);

    let mut second = f.draft("通讯补贴", PayItemKind::Earning, PaySource::Manual);
    assert!(f.save(&mut second));
    assert_eq!(second.code, "custom_002", "连着新增两个得到 custom_002");
    assert_eq!(f.items().len(), 27);

    // 停用的也占号：库里有一个停用的 custom_007，下一个是 custom_008
    f.custom_in_library("custom_007", ItemStatus::Inactive);
    let mut third = f.draft("夜班补贴", PayItemKind::Earning, PaySource::Manual);
    assert!(f.save(&mut third));
    assert_eq!(third.code, "custom_008");

    // 带了编码的原样用（两边的空白不算）；之后自动起的接着库里最大的号往下
    let mut named = f.draft("高温补贴", PayItemKind::Earning, PaySource::Manual);
    named.code = " heat_allowance ".to_string();
    assert!(f.save(&mut named));
    assert_eq!(named.code, "heat_allowance");
    assert!(f.item_in_library("heat_allowance").is_some());
    let mut fourth = f.draft("井下补贴", PayItemKind::Earning, PaySource::Manual);
    assert!(f.save(&mut fourth));
    assert_eq!(fourth.code, "custom_009");

    // 写法不对的编码被拒，什么都不写
    for bad in ["Transport", "transport-allowance", "交通补贴", "a b"] {
        let mut item = f.draft("测试", PayItemKind::Earning, PaySource::Manual);
        item.code = bad.to_string();
        let message = message_of(
            f.service
                .save_pay_item(&mut item)
                .expect_err("编码写法不对被拒"),
        );
        assert!(
            message.contains(&format!("编码「{bad}」")),
            "{bad}：{message}"
        );
        assert!(
            message.contains("只能由小写字母、数字和下划线组成"),
            "{bad}：{message}"
        );
        assert!(item.id.0 == 0, "被拒时不回填");
    }
    // 和已有的重复被拒（预置的、自定义的都算）
    for taken in [pay_item::FIXED_WAGE, "custom_001", "heat_allowance"] {
        let mut item = f.draft("测试", PayItemKind::Earning, PaySource::Manual);
        item.code = taken.to_string();
        assert_eq!(
            message_of(
                f.service
                    .save_pay_item(&mut item)
                    .expect_err("编码重复被拒")
            ),
            "这个编码已经被别的项目占用",
            "{taken}"
        );
        assert!(item.id.0 == 0, "被拒时不回填");
    }
    // 25 个预置 + custom_001、002、007、008、009 + heat_allowance
    assert_eq!(f.items().len(), 31, "被拒的都没写进去");

    let log = f.log_of(codes::entity::PAY_ITEM);
    let summaries: Vec<&str> = log.iter().map(|entry| entry.summary.as_str()).collect();
    assert_eq!(
        summaries,
        [
            "新增工资项目「井下补贴」",
            "新增工资项目「高温补贴」",
            "新增工资项目「夜班补贴」",
            "新增工资项目「通讯补贴」",
            "新增工资项目「交通补贴」",
        ]
    );
    let entity_ids: Vec<&str> = log.iter().map(|entry| entry.entity_id.as_str()).collect();
    assert_eq!(
        entity_ids,
        [
            "custom_009",
            "heat_allowance",
            "custom_008",
            "custom_002",
            "custom_001",
        ]
    );
}

/// 流水号取库里最大的那个加一：有 `custom_999` 时下一个是 `custom_1000`；`custom_abc` 不是"前缀加数字"的样子，不算流水号。
#[test]
fn custom_codes_follow_the_largest_number_in_the_library() {
    let f = Fixture::new("serial");
    f.custom_in_library("custom_abc", ItemStatus::Active);
    let mut first = f.draft("测试一", PayItemKind::Earning, PaySource::Manual);
    assert!(f.save(&mut first));
    assert_eq!(first.code, "custom_001", "custom_abc 不算流水号");

    f.custom_in_library("custom_999", ItemStatus::Active);
    let mut second = f.draft("测试二", PayItemKind::Earning, PaySource::Manual);
    assert!(f.save(&mut second));
    assert_eq!(second.code, "custom_1000", "超过三位数就按实际位数写");
}

// ---------- 工资项目：预置项目 ----------

/// 修改程序依赖的预置项目：编码、种类、来源、公式槽沿用库里的（提交上来的不同也不改），是不是程序依赖的也不改；
/// 名称、顺序、四个属性、取整方式、导出列、导出表头、说明都可以改（二期开发方案 3.1.1、3.4）。
/// 自定义项目的编码修改时也不改（它是各处认这一项用的键）。
#[test]
fn builtin_items_keep_their_code_kind_source_and_formula_while_the_rest_can_change() {
    let f = Fixture::new("builtin");
    let before = f.item(pay_item::FIXED_WAGE);
    assert!(before.builtin, "预置的项目是程序依赖的");
    assert!(before.in_gross, "预置的固定工资计入应发");
    assert_eq!(before.tax_attribute, TaxAttribute::None);

    let mut edited = before.clone();
    // 这几样提交上来的和库里的不同
    edited.code = "hacked".to_string();
    edited.kind = PayItemKind::Text;
    edited.source = PaySource::Manual;
    edited.formula = None;
    edited.builtin = false;
    // 这几样是可以改的
    edited.name = "固定工资（测试）".to_string();
    edited.sort_order = 77;
    edited.in_gross = false;
    edited.in_union_base = true;
    edited.tax_attribute = TaxAttribute::Taxable;
    edited.rounding = Rounding::TenYuan(RoundMethod::Floor);
    edited.export_column = " Z ".to_string();
    edited.export_header = "固定工资的导出表头".to_string();
    edited.note = " 测试说明 ".to_string();
    assert!(!f.save(&mut edited), "是修改");

    let after = f.item(pay_item::FIXED_WAGE);
    assert_eq!(after.id, before.id);
    assert_eq!(after.code, pay_item::FIXED_WAGE);
    assert_eq!(after.kind, PayItemKind::Earning);
    assert_eq!(after.source, PaySource::Formula);
    assert_eq!(after.formula, Some(PayFormula::FixedFromAnnual));
    assert!(after.builtin);
    assert_eq!(edited, after, "回填给调用方的就是存下去的那一份");
    assert_eq!(after.name, "固定工资（测试）");
    assert_eq!(after.sort_order, 77);
    assert!(!after.in_gross);
    assert!(after.in_union_base);
    assert_eq!(after.tax_attribute, TaxAttribute::Taxable);
    assert_eq!(after.rounding, Rounding::TenYuan(RoundMethod::Floor));
    assert_eq!(after.export_column, "Z");
    assert_eq!(after.export_header, "固定工资的导出表头");
    assert_eq!(after.note, "测试说明");
    assert!(f.item_in_library("hacked").is_none(), "编码没有改");
    assert_eq!(f.items().len(), 25, "没有多出一项");

    let log = f.audit(codes::audit::DICT_MAINTAIN, codes::entity::PAY_ITEM);
    assert_eq!(log.len(), 1);
    assert_eq!(log[0].entity_id, pay_item::FIXED_WAGE);
    assert_eq!(log[0].summary, "修改工资项目「固定工资（测试）」");
    assert_eq!(log[0].actor, BY);

    // 自定义项目：修改时编码也不改
    let mut custom = f.draft("交通补贴", PayItemKind::Earning, PaySource::Manual);
    assert!(f.save(&mut custom));
    let mut renamed = custom.clone();
    renamed.code = "another_code".to_string();
    renamed.name = "交通补助".to_string();
    f.save(&mut renamed);
    assert_eq!(renamed.code, custom.code);
    assert_eq!(renamed.name, "交通补助");
    assert_eq!(f.item(&custom.code).name, "交通补助");
    assert!(f.item_in_library("another_code").is_none());
}

// ---------- 工资项目：别的拒绝 ----------

/// 名称空着、数值来源和公式槽对不上、扣款项同时勾"计入应发"和"计入社保合计"（领域层的检查）都被拒，问题落在对应的字段上；
/// 什么都不写。
#[test]
fn items_with_a_blank_name_or_a_mismatched_formula_are_refused_on_the_right_field() {
    let f = Fixture::new("refuse");

    let mut blank = f.draft("   ", PayItemKind::Earning, PaySource::Manual);
    let issue = the_issue(
        f.service
            .save_pay_item(&mut blank)
            .expect_err("名称空着被拒"),
    );
    assert_eq!(issue.field, Some(FIELD_NAME));
    assert!(issue.message.contains("名称"), "{}", issue.message);

    // 手工的项目带着公式
    let mut with_formula = f.draft("测试", PayItemKind::Earning, PaySource::Manual);
    with_formula.formula = Some(PayFormula::Gross);
    let issue = the_issue(
        f.service
            .save_pay_item(&mut with_formula)
            .expect_err("来源和公式对不上被拒"),
    );
    assert_eq!(issue.field, Some(FIELD_FORMULA));
    assert_eq!(
        issue.message,
        "数值来源是「手工录入」的项目不能带公式；要按公式算，请把数值来源改成「按公式算」"
    );

    // 按公式算的却没有公式
    let mut formulaless = f.draft("测试", PayItemKind::Earning, PaySource::Formula);
    let issue = the_issue(
        f.service
            .save_pay_item(&mut formulaless)
            .expect_err("来源和公式对不上被拒"),
    );
    assert_eq!(issue.field, Some(FIELD_FORMULA));
    assert_eq!(
        issue.message,
        "数值来源是「按公式算」的项目必须有一个公式；不是按公式算的项目，请把数值来源改成别的"
    );

    // 扣款项同时勾"计入应发"和"计入社保合计"：文字和字段都是领域层 check_item_attrs 的
    let mut both = f.draft("测试扣款", PayItemKind::Deduction, PaySource::Manual);
    both.in_gross = true;
    both.in_social_total = true;
    let expected = check_item_attrs(&both).expect_err("领域层拒绝");
    let issue = the_issue(
        f.service
            .save_pay_item(&mut both)
            .expect_err("扣款项同时勾两项被拒"),
    );
    assert_eq!(issue, expected);
    assert_eq!(issue.field, Some("in_social_total"));
    assert!(issue.message.contains("不能同时勾选"), "{}", issue.message);

    // 修改预置项目时也一样：考勤扣款本来就计入应发，再勾"计入社保合计"被拒
    let mut attendance = f.item(pay_item::ATTENDANCE_DEDUCTION);
    assert!(attendance.in_gross);
    attendance.in_social_total = true;
    let issue = the_issue(
        f.service
            .save_pay_item(&mut attendance)
            .expect_err("扣款项同时勾两项被拒"),
    );
    assert_eq!(issue.field, Some("in_social_total"));
    assert!(
        !f.item(pay_item::ATTENDANCE_DEDUCTION).in_social_total,
        "库里不变"
    );

    assert_eq!(f.items().len(), 25, "被拒的都没写进去");
    assert!(f.log_of(codes::entity::PAY_ITEM).is_empty());
}

/// 修改库里没有的项目、作废库里没有的一版参数都被拒，不记日志。
#[test]
fn a_missing_item_or_version_cannot_be_modified_or_voided() {
    let f = Fixture::new("missing");
    let mut ghost = f.draft("测试", PayItemKind::Earning, PaySource::Manual);
    ghost.id = PayItemId(99999);
    assert_eq!(
        message_of(
            f.service
                .save_pay_item(&mut ghost)
                .expect_err("修改库里没有的项目被拒")
        ),
        "要修改的工资项目在数据文件里找不到了，请关掉对话框重新打开"
    );
    assert_eq!(
        message_of(
            f.service
                .void_pay_rule(PayRuleId(99999), "原因")
                .expect_err("作废库里没有的一版被拒")
        ),
        "要作废的这版参数在数据文件里找不到了，请关掉对话框重新打开"
    );
    assert_eq!(f.items().len(), 25);
    assert!(f.items().iter().all(|item| item.id.0 != 99999));
    assert!(f.log_of(codes::entity::PAY_ITEM).is_empty());
    assert!(f.log_of(codes::entity::PAY_RULE).is_empty());
}

/// 自定义的手工项目可以停用、再启用：停用后它还在项目清单里（状态是停用，名称不变）；日志注明停用和重新启用。
#[test]
fn a_custom_item_can_be_stopped_and_started_again() {
    let f = Fixture::new("toggle");
    let mut custom = f.draft("交通补贴", PayItemKind::Earning, PaySource::Manual);
    assert!(f.save(&mut custom));

    let mut stopped = custom.clone();
    stopped.status = ItemStatus::Inactive;
    f.save(&mut stopped);
    assert_eq!(f.item(&custom.code).status, ItemStatus::Inactive);
    assert_eq!(f.items().len(), 26, "停用不是删除，清单里仍有它");
    assert_eq!(f.item(&custom.code).name, "交通补贴");

    let mut started = f.item(&custom.code);
    started.status = ItemStatus::Active;
    f.save(&mut started);
    assert_eq!(f.item(&custom.code).status, ItemStatus::Active);

    let log = f.log_of(codes::entity::PAY_ITEM);
    let summaries: Vec<&str> = log.iter().map(|entry| entry.summary.as_str()).collect();
    assert_eq!(
        summaries,
        [
            "修改工资项目「交通补贴」（重新启用）",
            "修改工资项目「交通补贴」（停用）",
            "新增工资项目「交通补贴」",
        ]
    );
    assert!(
        log.iter()
            .all(|entry| entry.entity_id == custom.code
                && entry.action == codes::audit::DICT_MAINTAIN)
    );
}

// ---------- 工资项目：导出表头 ----------

/// 导出表头、导出列原样存（两边的空白不算）：填了读回来一样，并成一列的另一个项目不受影响，清空再存就是空的。
/// 导出时空着用名称是导出用例的事（WP37），这里不验证。
#[test]
fn an_export_header_is_saved_as_given_and_an_empty_one_stays_empty() {
    let f = Fixture::new("header");
    let mut medical = f.item(pay_item::SOCIAL_MEDICAL);
    assert_eq!(medical.export_header, "", "预置时导出表头是空的");
    assert_eq!(medical.export_column, "O");
    medical.export_header = " 代扣医疗基本险（含大病） ".to_string();
    medical.export_column = " O ".to_string();
    f.save(&mut medical);
    let stored = f.item(pay_item::SOCIAL_MEDICAL);
    assert_eq!(stored.export_header, "代扣医疗基本险（含大病）");
    assert_eq!(stored.export_column, "O");
    assert_eq!(
        f.item_in_library(pay_item::SOCIAL_MEDICAL)
            .map(|item| item.export_header),
        Some("代扣医疗基本险（含大病）".to_string())
    );
    // 并成一列的另一个项目不受影响；别的项目也还是空的
    assert_eq!(f.item(pay_item::SOCIAL_CRITICAL_ILLNESS).export_header, "");
    assert_eq!(f.item(pay_item::GROSS_PAY).export_header, "");

    // 清空再存：就是空的
    let mut cleared = stored;
    cleared.export_header = String::new();
    f.save(&mut cleared);
    assert_eq!(f.item(pay_item::SOCIAL_MEDICAL).export_header, "");
    assert_eq!(f.item(pay_item::SOCIAL_MEDICAL).export_column, "O");

    // 新增项目也可以带导出表头
    let mut custom = f.draft("交通补贴", PayItemKind::Earning, PaySource::Manual);
    custom.export_header = "交通补贴（导出）".to_string();
    custom.export_column = "Y".to_string();
    assert!(f.save(&mut custom));
    assert_eq!(f.item(&custom.code).export_header, "交通补贴（导出）");
}
