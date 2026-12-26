//! 社保公积金的领域逻辑（二期第 2 步开发方案 1.2、1.3）：险种与参保语义在 `pay_model`，
//! 这里是社保参数的编解码与"一个人一个月的个人部分"要用的纯函数。
//!
//! 三样东西：
//!
//! - **参数的值文本 ⇄ 行**（`parse_*` / `format_*`）：十个 `social.*` 键全是结构化的 JSON 或选择项，
//!   界面上的编辑器和历史版本对话框只能用这里的函数，不自己拼 JSON（同 `pay_rule` 里三个结构化键的做法——
//!   金额在 JSON 里是十进制元文本，不是 JSON 数字，红线 6）。`parse_*` 顺带做校验。
//! - **取好装成的类型**（[`SocialParams`]）：由 `pay_rule::resolve` 按缴费月份（归期 [`pay_rule::RuleScope::Contribution`]）
//!   装进 `PayRuleSet.social`。十个键**全部有版本**才是 `Some`——缺任何一个都按"参数没设置齐"处理，
//!   让人进"算不出来"，不拿半套参数猜着算（0.4"缺参数不炸"）。
//! - **计算函数**：[`contribution`]（截断 → 精确乘）、[`round_product`]（按项目取整）、[`critical_illness_person`]、
//!   [`unit_contribution`]（单位部分，只在缴费明细表出现）。金额一律整数"分" ＋ [`Decimal`]，禁止浮点（红线 6）；
//!   取整只在最后一步做一次（总纲 2.2），到元、到十元用的取整函数和工会经费是同一个（`payroll::round_decimal_to_multiple`）。
//!
//! 参考值是昆明的公开数据（`docs/phase2-step2/kunming-reference.md`），可信度分级照原文登记在各键的说明里；
//! 正式使用前由经办人按本单位实际执行的文件核对录入。

use std::collections::BTreeMap;

use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};

use crate::dates::YearMonth;
use crate::error::DomainError;
use crate::money;
use crate::pay_model::{PayRule, Rounding, SocialKind};
use crate::pay_rule;
use crate::pay_rule::keys;

// 十进制数或整数"分"超出能计算的范围时的说明（领域分册 1.4，与 payroll_run 同一句）。
const OUT_OF_RANGE: &str = "金额超出系统能计算的范围";

/// 本单位公积金下限用哪一档（`social.hpf_district` 的取值；0.3 假设 5：默认"一类区"，
/// 本单位实际属哪一类区未核实，由使用者录）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HpfDistrict {
    /// 一类区（昆明主城区：五华、盘龙、西山、官渡、呈贡、晋宁、安宁市、嵩明县）。
    Class1,
    /// 二类区（其他各县及东川区）。
    Class2,
    /// 三类区（磨憨—磨丁经济合作区）。
    Class3,
}

impl HpfDistrict {
    /// 全部取值。
    pub const ALL: [HpfDistrict; 3] = [
        HpfDistrict::Class1,
        HpfDistrict::Class2,
        HpfDistrict::Class3,
    ];

    /// 存库用的文字（`pay_rule` 选择项的编码）。
    pub const fn as_str(self) -> &'static str {
        match self {
            HpfDistrict::Class1 => "class1",
            HpfDistrict::Class2 => "class2",
            HpfDistrict::Class3 => "class3",
        }
    }

    /// 严格地认存库文字；认不出来是 `None`，不兜底。
    pub fn from_code(code: &str) -> Option<Self> {
        match code {
            "class1" => Some(Self::Class1),
            "class2" => Some(Self::Class2),
            "class3" => Some(Self::Class3),
            _ => None,
        }
    }

    /// 界面上的名称。
    pub const fn label(self) -> &'static str {
        match self {
            HpfDistrict::Class1 => "一类区",
            HpfDistrict::Class2 => "二类区",
            HpfDistrict::Class3 => "三类区",
        }
    }
}

/// 一个险种的单位比例和个人比例。栏目是 `Option`：比例栏可以留空（表示"还没设置"——工伤的行业费率、
/// 公积金的缴存比例都要本单位自己录，参考值里就有留空的例子），留空时计算不出数、记成问题，
/// **不能当成 0**——当成 0 就是不声不响地漏扣（0.2 第 11 条的同一道理）。
///
/// 公积金的值文本只有一个 `rate` 栏（"单位与个人一致"），解析时两栏装同一个值。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KindRates {
    /// 单位比例；只在缴费明细表用到。留空（`None`）时明细里写"未设置"。
    pub unit: Option<Decimal>,
    /// 个人比例；算 K/M/O/P 各槽的个人部分用。
    pub person: Option<Decimal>,
}

/// 一套基数上下限：低于下限按下限、高于上限按上限（0.2 第 1 条）。单位"分"。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Bounds {
    pub lower_cents: i64,
    pub upper_cents: i64,
}

/// 公积金的上下限：三个档位的下限都带着，用哪一档由 `social.hpf_district` 决定（昆明参考第 4 节）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HpfBounds {
    pub upper_cents: i64,
    /// 一类区的下限（值文本里的 `lower` 栏）。
    pub lower_class1: i64,
    pub lower_class2: i64,
    pub lower_class3: i64,
}

impl HpfBounds {
    /// 本单位那一档的下限。
    pub fn lower_for(self, district: HpfDistrict) -> i64 {
        match district {
            HpfDistrict::Class1 => self.lower_class1,
            HpfDistrict::Class2 => self.lower_class2,
            HpfDistrict::Class3 => self.lower_class3,
        }
    }
}

/// 大病医疗的固定加项（答复④）：个人部分每月固定金额、不乘基数；单位部分只在缴费明细表出现。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CriticalIllness {
    /// 单位部分（元/月/人），只进缴费明细。
    pub unit_cents: i64,
    /// 个人部分（元/月/人），大病槽的金额就是它。
    pub person_cents: i64,
}

/// 算一个缴费月份要用的社保参数（由 `pay_rule::resolve` 装进 `PayRuleSet.social`）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SocialParams {
    /// 每个险种的单位比例、个人比例（键是 [`SocialKind`] 的存库文字）。
    /// maternity / injury 个人不缴，它们的个人栏只有在缴费明细表才用得到。
    pub rates: BTreeMap<String, KindRates>,
    /// 养老、失业、医疗（含生育）、工伤四个险种共用的基数上下限（云南口径，昆明参考第 2 节）。
    pub insurance_bounds: Bounds,
    /// 公积金的上下限（下限按档位取，见 [`bounds_of`]）。
    pub hpf_bounds: HpfBounds,
    /// 本单位公积金下限用哪一档（`social.hpf_district` 的取值）。
    pub hpf_district: HpfDistrict,
    /// 大病医疗的固定加项。
    pub critical_illness: CriticalIllness,
}

// ---------- 按缴费月份装参数（pay_rule::resolve 调用） ----------

/// 社保的十个键。`is_for_calculation` 不含它们（缺版本不报"还没有设置"），归期是缴费月份；
/// 取版、校验、装 [`SocialParams`] 都按这份清单，改键名只改这一处。
const SOCIAL_KEYS: [&str; 10] = [
    keys::RATE_PENSION,
    keys::RATE_UNEMPLOYMENT,
    keys::RATE_MEDICAL,
    keys::RATE_MATERNITY,
    keys::RATE_INJURY,
    keys::RATE_HPF,
    keys::BASE_BOUNDS,
    keys::HPF_BOUNDS,
    keys::CRITICAL_ILLNESS,
    keys::HPF_DISTRICT,
];

/// 按缴费月份取齐社保参数（二期第 2 步开发方案 1.2 的"两分支"）：
///
/// - 十个键**一个版本都没有** → `Ok(None)`（旧快照、没启用自动计算的库走这条路，计算里根本不碰社保）；
/// - **有版本但值不对** → 整月报错（`field` 是键，文字指向缴费参数页）；
/// - 有版本但不齐（部分键还没存）→ 也是 `Ok(None)`，让人进"算不出来"、文字指去缴费参数页——
///   不拿半套参数猜着算。已有的版本照样校验，坏值藏不住。
///
/// `contribution_month` 是缴费月份；缴费月份默认等于工资月份（二期方案 5.8），调用方传工资月份即可。
///
/// 对外公开是给服务层的"缴费明细表导出"用的（2026-12-26）：它只要社保参数、不该被工资和个税参数
/// 挡住，所以不走 [`crate::pay_rule::resolve`] 整套取值；装参的规则仍然只在这一处。
pub fn assemble(
    rules: &[PayRule],
    contribution_month: YearMonth,
) -> Result<Option<SocialParams>, DomainError> {
    let text_of = |key: &str| -> Option<String> {
        pay_rule::effective(rules, key, contribution_month)
            .map(|rule| rule.value_text.trim().to_string())
    };
    // 先逐键取版、校验（validate_rule 认的就是去过空白的那一份），缺的记下来；
    // 有版本但值不对在这里就报错，哪怕最后装不成 SocialParams
    let mut rates = BTreeMap::new();
    let mut insurance_bounds: Option<Bounds> = None;
    let mut hpf_bounds: Option<HpfBounds> = None;
    let mut hpf_district: Option<HpfDistrict> = None;
    let mut critical_illness: Option<CriticalIllness> = None;
    let mut missing: Vec<&str> = Vec::new();
    for key in SOCIAL_KEYS {
        let Some(value) = text_of(key) else {
            missing.push(key);
            continue;
        };
        if let Err(problem) = pay_rule::validate_rule(key, &value) {
            let label = pay_rule::spec(key).map_or(key, |spec| spec.label);
            return Err(DomainError::new(
                key,
                format!(
                    "「{label}」的值「{value}」不对：{}；请到缴费参数里改正",
                    problem.message
                ),
            ));
        }
        match parse_value(key, &value)? {
            ParsedValue::Rate(kind, kind_rates) => {
                rates.insert(kind.as_str().to_string(), kind_rates);
            }
            ParsedValue::Bounds(bounds) => insurance_bounds = Some(bounds),
            ParsedValue::HpfBounds(bounds) => hpf_bounds = Some(bounds),
            ParsedValue::CriticalIllness(illness) => critical_illness = Some(illness),
            ParsedValue::District(district) => hpf_district = Some(district),
        }
    }
    if !missing.is_empty() {
        return Ok(None);
    }
    Ok(Some(SocialParams {
        rates,
        insurance_bounds: insurance_bounds.expect("上下限那一步已装"),
        hpf_bounds: hpf_bounds.expect("公积金上下限那一步已装"),
        hpf_district: hpf_district.expect("档位那一步已装"),
        critical_illness: critical_illness.expect("大病固定加项那一步已装"),
    }))
}

/// 装参时各键解析结果的去处；给 `assemble` 内部用，不对外。
enum ParsedValue {
    Rate(SocialKind, KindRates),
    Bounds(Bounds),
    HpfBounds(HpfBounds),
    CriticalIllness(CriticalIllness),
    District(HpfDistrict),
}

fn parse_value(key: &'static str, value: &str) -> Result<ParsedValue, DomainError> {
    match key {
        keys::RATE_PENSION => Ok(ParsedValue::Rate(
            SocialKind::Pension,
            parse_social_rates(key, value, SocialKind::Pension)?,
        )),
        keys::RATE_UNEMPLOYMENT => Ok(ParsedValue::Rate(
            SocialKind::Unemployment,
            parse_social_rates(key, value, SocialKind::Unemployment)?,
        )),
        keys::RATE_MEDICAL => Ok(ParsedValue::Rate(
            SocialKind::Medical,
            parse_social_rates(key, value, SocialKind::Medical)?,
        )),
        keys::RATE_MATERNITY => Ok(ParsedValue::Rate(
            SocialKind::Maternity,
            parse_social_rates(key, value, SocialKind::Maternity)?,
        )),
        keys::RATE_INJURY => Ok(ParsedValue::Rate(
            SocialKind::Injury,
            parse_social_rates(key, value, SocialKind::Injury)?,
        )),
        keys::RATE_HPF => Ok(ParsedValue::Rate(
            SocialKind::Hpf,
            parse_social_rates(key, value, SocialKind::Hpf)?,
        )),
        keys::BASE_BOUNDS => Ok(ParsedValue::Bounds(parse_social_bounds(key, value)?)),
        keys::HPF_BOUNDS => Ok(ParsedValue::HpfBounds(parse_social_hpf_bounds(key, value)?)),
        keys::CRITICAL_ILLNESS => Ok(ParsedValue::CriticalIllness(parse_critical_illness(
            key, value,
        )?)),
        keys::HPF_DISTRICT => Ok(ParsedValue::District(parse_hpf_district(key, value)?)),
        _ => Err(DomainError::general(format!(
            "「{key}」不是社保的键，装不成社保参数"
        ))),
    }
}

// 装参用的可空容器（各键都解析出来了才装成 SocialParams）。

// ---------- 值文本 ⇄ 行 ----------

// 值文本的形状。比例和金额栏一律是字符串：写成 JSON 数字算格式不对（JSON 数字是浮点，红线 6）。
// 栏目留空（""）表示"还没设置"——工伤的行业费率、公积金的缴存比例要本单位自己录；
// `#[serde(default)]` 让"漏写了这一栏"和"写了空串"同义，少写一栏不算格式错。

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct PairRateJson {
    #[serde(default)]
    unit: String,
    #[serde(default)]
    person: String,
}

/// 公积金的值文本只有一个 `rate` 栏：单位与个人一致，5%～12% 由单位自主申报（昆明参考第 4 节）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct SingleRateJson {
    #[serde(default)]
    rate: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct BoundsJson {
    upper: String,
    lower: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct HpfBoundsJson {
    upper: String,
    lower: String,
    lower_class2: String,
    lower_class3: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct CriticalIllnessJson {
    unit: String,
    person: String,
}

/// 根本不是 JSON、形状不对时的统一说法（领域分册 2.3：少一项、多一个不认识的键、栏位类型不对都算格式不对）。
fn shape_error(key: &'static str, label: &str, error: impl std::fmt::Display) -> DomainError {
    DomainError::new(key, format!("「{label}」的格式不对：{error}"))
}

fn label_of(key: &'static str) -> &'static str {
    pay_rule::spec(key).map_or(key, |spec| spec.label)
}

/// 比例栏：空串是"还没设置"（`None`）；写了就按比例的规矩认（0～1、最多 4 位小数）。
fn optional_ratio(
    key: &'static str,
    what: &str,
    text: &str,
) -> Result<Option<Decimal>, DomainError> {
    let text = text.trim();
    if text.is_empty() {
        return Ok(None);
    }
    pay_rule::parse_ratio(text).map(Some).map_err(|error| {
        DomainError::new(
            key,
            format!("「{}」的{what}{}", label_of(key), error.message),
        )
    })
}

/// 金额栏（十进制元文本 → 分）：必须有值。
fn required_cents(key: &'static str, what: &str, text: &str) -> Result<i64, DomainError> {
    let text = text.trim();
    match money::parse_cents(text) {
        Ok(Some(cents)) => Ok(cents),
        Ok(None) | Err(_) => Err(DomainError::new(
            key,
            format!(
                "「{}」的{what}「{text}」要写成金额，例如 22017.00",
                label_of(key)
            ),
        )),
    }
}

/// 五个险种的费率值文本 → 行：`{"unit":"0.16","person":"0.08"}`；公积金是 `{"rate":"0.05"}` 一栏
/// （单位与个人一致）。比例留空表示还没设置；写了的按 [`pay_rule::parse_ratio`] 认。
/// 根本不是 JSON、多写少写不认识的键、把公积金写成两栏或别的险种写成 `rate` 一栏，都算格式不对。
pub fn parse_social_rates(
    key: &'static str,
    value: &str,
    kind: SocialKind,
) -> Result<KindRates, DomainError> {
    let label = label_of(key);
    if kind == SocialKind::Hpf {
        let row: SingleRateJson =
            serde_json::from_str(value).map_err(|error| shape_error(key, label, error))?;
        let rate = optional_ratio(key, "缴存比例", &row.rate)?;
        return Ok(KindRates {
            unit: rate,
            person: rate,
        });
    }
    let row: PairRateJson =
        serde_json::from_str(value).map_err(|error| shape_error(key, label, error))?;
    Ok(KindRates {
        unit: optional_ratio(key, "单位比例", &row.unit)?,
        person: optional_ratio(key, "个人比例", &row.person)?,
    })
}

/// 费率的行 → 值文本：公积金写 `{"rate":"…"}`（两栏装的是同一个值），其余写 `{"unit":"…","person":"…"}`；
/// 还没设置的栏写成空串。不校验，传进来的行是编辑器校验过的。
pub fn format_social_rates(rates: &KindRates, kind: SocialKind) -> String {
    let text = if kind == SocialKind::Hpf {
        let rate = rates
            .person
            .map(|value| value.to_string())
            .unwrap_or_default();
        serde_json::to_string(&SingleRateJson { rate })
    } else {
        serde_json::to_string(&PairRateJson {
            unit: rates
                .unit
                .map(|value| value.to_string())
                .unwrap_or_default(),
            person: rates
                .person
                .map(|value| value.to_string())
                .unwrap_or_default(),
        })
    };
    // 行里只有字符串，写成 JSON 不会失败
    text.expect("费率的行只有字符串，序列化不会失败")
}

/// 四个社保险种共用上下限的值文本 → 行：`{"upper":"22017.00","lower":"4403.00"}`。
/// 两栏都要有值；上限不小于下限（云南口径：上限 = 基准 × 300%，下限 = 基准 × 60%）。
pub fn parse_social_bounds(key: &'static str, value: &str) -> Result<Bounds, DomainError> {
    let label = label_of(key);
    let row: BoundsJson =
        serde_json::from_str(value).map_err(|error| shape_error(key, label, error))?;
    let upper_cents = required_cents(key, "上限", &row.upper)?;
    let lower_cents = required_cents(key, "下限", &row.lower)?;
    if upper_cents < lower_cents {
        return Err(DomainError::new(
            key,
            format!(
                "「{label}」的上限（{}）不能低于下限（{}）",
                row.upper.trim(),
                row.lower.trim()
            ),
        ));
    }
    Ok(Bounds {
        lower_cents,
        upper_cents,
    })
}

/// 上下限的行 → 值文本：固定两位小数的元。不校验。
pub fn format_social_bounds(bounds: &Bounds) -> String {
    let row = BoundsJson {
        upper: plain_yuan(bounds.upper_cents),
        lower: plain_yuan(bounds.lower_cents),
    };
    serde_json::to_string(&row).expect("上下限的行只有字符串，序列化不会失败")
}

/// 公积金上下限的值文本 → 行：`{"upper":"32543.00","lower":"2270.00","lower_class2":"2120.00","lower_class3":"1970.00"}`。
/// `lower` 是一类区的下限；四栏都要有值，上限不小于三个下限。
pub fn parse_social_hpf_bounds(key: &'static str, value: &str) -> Result<HpfBounds, DomainError> {
    let label = label_of(key);
    let row: HpfBoundsJson =
        serde_json::from_str(value).map_err(|error| shape_error(key, label, error))?;
    let upper_cents = required_cents(key, "上限", &row.upper)?;
    let lower_class1 = required_cents(key, "一类区下限", &row.lower)?;
    let lower_class2 = required_cents(key, "二类区下限", &row.lower_class2)?;
    let lower_class3 = required_cents(key, "三类区下限", &row.lower_class3)?;
    for (what, lower) in [
        ("一类区下限", lower_class1),
        ("二类区下限", lower_class2),
        ("三类区下限", lower_class3),
    ] {
        if upper_cents < lower {
            return Err(DomainError::new(
                key,
                format!("「{label}」的上限不能低于{what}"),
            ));
        }
    }
    Ok(HpfBounds {
        upper_cents,
        lower_class1,
        lower_class2,
        lower_class3,
    })
}

/// 公积金上下限的行 → 值文本。不校验。
pub fn format_social_hpf_bounds(bounds: &HpfBounds) -> String {
    let row = HpfBoundsJson {
        upper: plain_yuan(bounds.upper_cents),
        lower: plain_yuan(bounds.lower_class1),
        lower_class2: plain_yuan(bounds.lower_class2),
        lower_class3: plain_yuan(bounds.lower_class3),
    };
    serde_json::to_string(&row).expect("公积金上下限的行只有字符串，序列化不会失败")
}

/// 大病固定加项的值文本 → 行：`{"unit":"37.70","person":"1.00"}`，两栏都要有值、不为负。
pub fn parse_critical_illness(
    key: &'static str,
    value: &str,
) -> Result<CriticalIllness, DomainError> {
    let label = label_of(key);
    let row: CriticalIllnessJson =
        serde_json::from_str(value).map_err(|error| shape_error(key, label, error))?;
    Ok(CriticalIllness {
        unit_cents: required_cents(key, "单位部分", &row.unit)?,
        person_cents: required_cents(key, "个人部分", &row.person)?,
    })
}

/// 大病固定加项的行 → 值文本。不校验。
pub fn format_critical_illness(illness: &CriticalIllness) -> String {
    let row = CriticalIllnessJson {
        unit: plain_yuan(illness.unit_cents),
        person: plain_yuan(illness.person_cents),
    };
    serde_json::to_string(&row).expect("大病固定加项的行只有字符串，序列化不会失败")
}

/// `social.hpf_district` 的值文本 → 档位：只能是 class1 / class2 / class3。
pub fn parse_hpf_district(key: &'static str, value: &str) -> Result<HpfDistrict, DomainError> {
    let text = value.trim();
    HpfDistrict::from_code(text).ok_or_else(|| {
        DomainError::new(
            key,
            format!(
                "「{}」只能是「一类区」「二类区」「三类区」之一（写成 class1 / class2 / class3），现在填的是「{text}」",
                label_of(key)
            ),
        )
    })
}

/// "分"写成不带千分位的元、固定两位小数（值文本里的写法；与 `pay_rule` 的写法一致）。
fn plain_yuan(cents: i64) -> String {
    let sign = if cents < 0 { "-" } else { "" };
    let absolute = cents.unsigned_abs();
    format!("{sign}{}.{:02}", absolute / 100, absolute % 100)
}

// ---------- 计算 ----------

/// 一个险种算个人部分要用的上下限：四个社保险种共用一套（云南口径），公积金按本单位的档位取下限。
pub fn bounds_of(params: &SocialParams, kind: SocialKind) -> Bounds {
    match kind {
        SocialKind::Hpf => Bounds {
            lower_cents: params.hpf_bounds.lower_for(params.hpf_district),
            upper_cents: params.hpf_bounds.upper_cents,
        },
        SocialKind::Pension
        | SocialKind::Medical
        | SocialKind::Unemployment
        | SocialKind::Maternity
        | SocialKind::Injury => params.insurance_bounds,
    }
}

/// 基数按上下限截断：低于下限按下限、高于上限按上限、正好等于照原样（0.2 第 1 条）。
pub fn clamp_base(base_cents: i64, bounds: &Bounds) -> i64 {
    base_cents.clamp(bounds.lower_cents, bounds.upper_cents)
}

/// 截断后的基数精确乘比例，积的单位还是"分"（可以带小数）；取整由调用方按项目的取整方式做
/// （[`round_product`]）。基数或比例超出能计算的范围时报错。
pub fn contribution(
    base_cents: i64,
    bounds: &Bounds,
    rate: Decimal,
) -> Result<Decimal, DomainError> {
    let base = clamp_base(base_cents, bounds);
    Decimal::from(base)
        .checked_mul(rate)
        .ok_or_else(|| DomainError::general(OUT_OF_RANGE))
}

/// 把"分"单位的十进制积按项目的取整方式取整成整数分：到分是四舍五入到整数分
/// （乘出来的积带小数，不取整写不进工资表），到元、到十元各按方法。
/// 和工会经费的取整是同一个函数（`payroll::round_decimal_to_multiple`），两处的约定才不会不一样。
pub fn round_product(product: Decimal, rounding: Rounding) -> Result<i64, DomainError> {
    crate::payroll::round_decimal_to_multiple(product, rounding.unit_cents(), rounding.method())
}

/// 大病医疗的个人部分：参数里的固定金额，不乘基数（答复④）。
pub fn critical_illness_person(params: &SocialParams) -> i64 {
    params.critical_illness.person_cents
}

/// 单位部分：截断后的基数精确乘单位比例，保留到分、四舍五入（0.2 第 12 条——取整参数管的是
/// 个人代扣，单位部分只在缴费明细表出现，不做参数）。
pub fn unit_contribution(
    base_cents: i64,
    bounds: &Bounds,
    rate: Decimal,
) -> Result<i64, DomainError> {
    let product = contribution(base_cents, bounds, rate)?;
    crate::payroll::round_decimal_to_multiple(product, 1, crate::pay_model::RoundMethod::HalfUp)
}

#[cfg(test)]
mod tests {
    use super::*;
    use rust_decimal::Decimal;

    fn dec(text: &str) -> Decimal {
        Decimal::from_str_exact(text).expect("测试用的十进制数")
    }

    fn bounds(lower: i64, upper: i64) -> Bounds {
        Bounds {
            lower_cents: lower,
            upper_cents: upper,
        }
    }

    /// 昆明参考的整套参考值（1.3 的表格），装成 SocialParams。
    fn kunming() -> SocialParams {
        let mut rates = BTreeMap::new();
        rates.insert(
            SocialKind::Pension.as_str().to_string(),
            KindRates {
                unit: Some(dec("0.16")),
                person: Some(dec("0.08")),
            },
        );
        rates.insert(
            SocialKind::Unemployment.as_str().to_string(),
            KindRates {
                unit: Some(dec("0.007")),
                person: Some(dec("0.003")),
            },
        );
        rates.insert(
            SocialKind::Medical.as_str().to_string(),
            KindRates {
                unit: Some(dec("0.099")),
                person: Some(dec("0.02")),
            },
        );
        rates.insert(
            SocialKind::Maternity.as_str().to_string(),
            KindRates {
                unit: Some(dec("0")),
                person: Some(dec("0")),
            },
        );
        rates.insert(
            SocialKind::Injury.as_str().to_string(),
            KindRates {
                unit: None,
                person: Some(dec("0")),
            },
        );
        rates.insert(
            SocialKind::Hpf.as_str().to_string(),
            KindRates {
                unit: Some(dec("0.05")),
                person: Some(dec("0.05")),
            },
        );
        SocialParams {
            rates,
            insurance_bounds: bounds(440_300, 2_201_700),
            hpf_bounds: HpfBounds {
                upper_cents: 3_254_300,
                lower_class1: 227_000,
                lower_class2: 212_000,
                lower_class3: 197_000,
            },
            hpf_district: HpfDistrict::Class1,
            critical_illness: CriticalIllness {
                unit_cents: 3_770,
                person_cents: 100,
            },
        }
    }

    // ---------- 边界 1：基数按上下限截断；公积金按下限档位 ----------

    #[test]
    fn base_is_clamped_to_the_bounds() {
        let kunming = kunming();
        let insurance = bounds(440_300, 2_201_700);
        // 低于下限按下限：4,000.00 → 4,403.00；高于上限按上限：40,000.00 → 22,017.00；正好等于照原样
        assert_eq!(clamp_base(400_000, &insurance), 440_300);
        assert_eq!(clamp_base(4_000_000, &insurance), 2_201_700);
        assert_eq!(clamp_base(440_300, &insurance), 440_300);
        assert_eq!(clamp_base(2_201_700, &insurance), 2_201_700);
        // 养老个人 8%：下限 4,403.00 × 8% = 352.24（35224 分）；上限 22,017.00 × 8% = 1,761.36（176136 分）
        let pension = SocialKind::Pension;
        assert_eq!(
            contribution(400_000, &bounds_of(&kunming, pension), dec("0.08")),
            Ok(dec("35224")),
            "积的单位是分"
        );
        assert_eq!(
            contribution(4_000_000, &bounds_of(&kunming, pension), dec("0.08")),
            Ok(dec("176136"))
        );
        assert_eq!(
            contribution(2_201_700, &bounds_of(&kunming, pension), dec("0.08")),
            Ok(dec("176136")),
            "正好等于上限：截断前后一样"
        );
    }

    #[test]
    fn hpf_uses_the_district_lower_bound() {
        let kunming = kunming();
        let hpf = SocialKind::Hpf;
        // 一类区下限 2,270.00；二类 2,120.00；三类 1,970.00；上限共用 32,543.00
        assert_eq!(
            bounds_of(&kunming, hpf),
            Bounds {
                lower_cents: 227_000,
                upper_cents: 3_254_300
            }
        );
        let mut other = kunming.clone();
        other.hpf_district = HpfDistrict::Class2;
        assert_eq!(bounds_of(&other, hpf).lower_cents, 212_000);
        other.hpf_district = HpfDistrict::Class3;
        assert_eq!(bounds_of(&other, hpf).lower_cents, 197_000);
        // 四个社保险种共用一套：养老、医疗、失业和公积金的取法不同源
        assert_eq!(
            bounds_of(&kunming, SocialKind::Medical),
            kunming.insurance_bounds
        );
    }

    // ---------- 边界 3、5：固定加项；三位小数比例的精确性 ----------

    #[test]
    fn critical_illness_is_a_fixed_amount_not_times_the_base() {
        let kunming = kunming();
        // 个人 1.00 元照加；单位 37.70 元只在参数里（缴费明细用），不进工资表
        assert_eq!(critical_illness_person(&kunming), 100);
        assert_eq!(kunming.critical_illness.unit_cents, 3_770);
    }

    #[test]
    fn three_decimal_rates_multiply_exactly() {
        // 0.007（失业单位 0.7%）和 0.003（失业个人 0.3%）乘 4,403.00：这笔账必须是精确小数，不是浮点
        let insurance = bounds(440_300, 2_201_700);
        assert_eq!(
            contribution(440_300, &insurance, dec("0.003")),
            Ok(dec("1320.9")),
            "4,403.00 × 0.3% = 13.209 元（1320.9 分）"
        );
        assert_eq!(
            round_product(dec("1320.9"), Rounding::Cent),
            Ok(1321),
            "到分：13.209 → 13.21（五也进位）"
        );
        assert_eq!(
            contribution(440_300, &insurance, dec("0.007")),
            Ok(dec("3082.1")),
            "4,403.00 × 0.7% = 30.821 元（单位 0.007 同样精确）"
        );
        // 0.16 × 上限 22,017.00 = 3,522.72 元，积恰好两位小数（整数分）
        assert_eq!(
            contribution(2_201_700, &insurance, dec("0.16")),
            Ok(dec("352272")),
        );
    }

    // ---------- 边界 4：三种取整方法 ----------

    #[test]
    fn product_rounds_by_the_item_setting() {
        // 到分（项目默认）：四舍五入到整数分，五也进位、远离零
        assert_eq!(round_product(dec("1320.9"), Rounding::Cent), Ok(1321));
        assert_eq!(round_product(dec("1320.4"), Rounding::Cent), Ok(1320));
        assert_eq!(round_product(dec("1320.5"), Rounding::Cent), Ok(1321));
        // 到元（公积金预置的取整）
        let yuan_half_up = Rounding::Yuan(crate::pay_model::RoundMethod::HalfUp);
        assert_eq!(
            round_product(dec("22015"), yuan_half_up),
            Ok(22000),
            "220.15 → 220.00"
        );
        assert_eq!(
            round_product(dec("22051"), yuan_half_up),
            Ok(22100),
            "220.51 → 221.00"
        );
        // 到元、向下 / 向上（使用者改过的取整方式也照走）
        assert_eq!(
            round_product(
                dec("22051"),
                Rounding::Yuan(crate::pay_model::RoundMethod::Floor)
            ),
            Ok(22000)
        );
        assert_eq!(
            round_product(
                dec("22001"),
                Rounding::Yuan(crate::pay_model::RoundMethod::Ceil)
            ),
            Ok(22100)
        );
        // 到十元：13.21 元取整到十元是 10.00 元
        assert_eq!(
            round_product(
                dec("1320.9"),
                Rounding::TenYuan(crate::pay_model::RoundMethod::HalfUp)
            ),
            Ok(1000)
        );
    }

    // ---------- 单位部分：到分四舍五入 ----------

    #[test]
    fn unit_side_rounds_half_up_to_cents() {
        let insurance = bounds(440_300, 2_201_700);
        // 医疗单位 9.9%：4,403.00 × 9.9% = 435.897 → 435.90
        assert_eq!(
            unit_contribution(440_300, &insurance, dec("0.099")),
            Ok(43_590)
        );
        // 养老单位 16%：4,403.00 × 16% = 704.48，积恰好两位小数
        assert_eq!(
            unit_contribution(440_300, &insurance, dec("0.16")),
            Ok(70_448)
        );
        // 截断先做：低于下限按下限算
        assert_eq!(
            unit_contribution(400_000, &insurance, dec("0.16")),
            Ok(70_448)
        );
        // 失业单位 0.7%：4,403.00 × 0.7% = 30.821 → 30.82
        assert_eq!(
            unit_contribution(440_300, &insurance, dec("0.007")),
            Ok(3_082)
        );
    }

    // ---------- 值文本 ⇄ 行 ----------

    #[test]
    fn rates_round_trip_through_their_text() {
        for (kind, unit, person) in [
            (SocialKind::Pension, "0.16", "0.08"),
            (SocialKind::Unemployment, "0.007", "0.003"),
            (SocialKind::Medical, "0.099", "0.02"),
            (SocialKind::Maternity, "0", "0"),
        ] {
            let text = format!(r#"{{"unit":"{unit}","person":"{person}"}}"#);
            let rates =
                parse_social_rates(keys::RATE_PENSION, &text, kind).expect("两栏的写法认得出");
            assert_eq!(rates.unit, Some(dec(unit)), "{kind:?}");
            assert_eq!(rates.person, Some(dec(person)), "{kind:?}");
            assert_eq!(
                format_social_rates(&rates, kind),
                text,
                "{kind:?}：往返一字不差"
            );
        }
        // 公积金是单栏：写进去的和读回来的都是 {"rate":"…"}
        let text = r#"{"rate":"0.05"}"#;
        let rates =
            parse_social_rates(keys::RATE_HPF, text, SocialKind::Hpf).expect("单栏的写法认得出");
        assert_eq!(rates.unit, Some(dec("0.05")));
        assert_eq!(rates.person, Some(dec("0.05")), "单位与个人一致");
        assert_eq!(format_social_rates(&rates, SocialKind::Hpf), text);
        // 留空的栏表示还没设置（工伤的行业费率、公积金的缴存比例要本单位自己录）
        let rates = parse_social_rates(
            keys::RATE_INJURY,
            r#"{"unit":"","person":"0"}"#,
            SocialKind::Injury,
        )
        .expect("留空合法");
        assert_eq!(rates.unit, None, "留空不是 0：不能不声不响地漏");
        assert_eq!(rates.person, Some(dec("0")));
        let rates = parse_social_rates(keys::RATE_HPF, r#"{"rate":""}"#, SocialKind::Hpf)
            .expect("留空合法");
        assert_eq!(rates.unit, None);
        // 格式不对的几种
        for (key, value, kind, needle) in [
            (
                keys::RATE_PENSION,
                "坏 json",
                SocialKind::Pension,
                "格式不对",
            ),
            (
                keys::RATE_PENSION,
                r#"{"unit":"0.16","person":"0.08","note":"x"}"#,
                SocialKind::Pension,
                "格式不对",
            ),
            (
                keys::RATE_PENSION,
                r#"{"rate":"0.08"}"#,
                SocialKind::Pension,
                "格式不对",
            ),
            (
                keys::RATE_HPF,
                r#"{"unit":"0.05","person":"0.05"}"#,
                SocialKind::Hpf,
                "格式不对",
            ),
            (
                keys::RATE_PENSION,
                r#"{"unit":"0.16","person":"0.085555"}"#,
                SocialKind::Pension,
                "最多 4 位小数",
            ),
            (
                keys::RATE_PENSION,
                r#"{"unit":"1.6","person":"0.08"}"#,
                SocialKind::Pension,
                "0 到 1",
            ),
            (
                keys::RATE_PENSION,
                r#"{"unit":"百分之十六","person":"0.08"}"#,
                SocialKind::Pension,
                "不是数",
            ),
        ] {
            let error = parse_social_rates(key, value, kind).expect_err("不该通过");
            assert_eq!(error.field, Some(key), "{value}");
            assert!(error.message.contains(needle), "{value}: {}", error.message);
            assert!(
                error.message.contains('「'),
                "文字带上键的名称：{}",
                error.message
            );
        }
    }

    #[test]
    fn bounds_round_trip_through_their_text() {
        let text = r#"{"upper":"22017.00","lower":"4403.00"}"#;
        let parsed = parse_social_bounds(keys::BASE_BOUNDS, text).expect("参考值合法");
        assert_eq!(parsed, bounds(440_300, 2_201_700));
        assert_eq!(format_social_bounds(&parsed), text, "参考值就是规范写法");
        // 上限低于下限被拦
        let error = parse_social_bounds(
            keys::BASE_BOUNDS,
            r#"{"upper":"4403.00","lower":"22017.00"}"#,
        )
        .expect_err("上限不能低于下限");
        assert!(error.message.contains("不能低于"), "{}", error.message);
        // 金额栏留空、写成数字、缺栏都不行
        for bad in [
            r#"{"upper":"","lower":"4403.00"}"#,
            r#"{"upper":22017,"lower":"4403.00"}"#,
            r#"{"upper":"22017.00"}"#,
            r#"{"upper":"22017.00","lower":"4403.00","note":"x"}"#,
            "坏 json",
        ] {
            let error = parse_social_bounds(keys::BASE_BOUNDS, bad).expect_err("不该通过");
            assert_eq!(error.field, Some(keys::BASE_BOUNDS), "{bad}");
        }
        // 公积金的四栏
        let text = r#"{"upper":"32543.00","lower":"2270.00","lower_class2":"2120.00","lower_class3":"1970.00"}"#;
        let parsed = parse_social_hpf_bounds(keys::HPF_BOUNDS, text).expect("参考值合法");
        assert_eq!(parsed.lower_for(HpfDistrict::Class1), 227_000);
        assert_eq!(parsed.lower_for(HpfDistrict::Class2), 212_000);
        assert_eq!(parsed.lower_for(HpfDistrict::Class3), 197_000);
        assert_eq!(format_social_hpf_bounds(&parsed), text);
        let error = parse_social_hpf_bounds(
            keys::HPF_BOUNDS,
            r#"{"upper":"1970.00","lower":"2270.00","lower_class2":"2120.00","lower_class3":"1970.00"}"#,
        )
        .expect_err("上限不能低于任何一个下限");
        assert!(error.message.contains("上限"), "{}", error.message);
        // 大病固定加项
        let text = r#"{"unit":"37.70","person":"1.00"}"#;
        let parsed = parse_critical_illness(keys::CRITICAL_ILLNESS, text).expect("参考值合法");
        assert_eq!(
            parsed,
            CriticalIllness {
                unit_cents: 3_770,
                person_cents: 100
            }
        );
        assert_eq!(format_critical_illness(&parsed), text);
        // 档位的选择项
        assert_eq!(
            parse_hpf_district(keys::HPF_DISTRICT, " class1 "),
            Ok(HpfDistrict::Class1)
        );
        assert_eq!(
            parse_hpf_district(keys::HPF_DISTRICT, "no_such")
                .expect_err("不该通过")
                .message,
            "「本单位公积金下限用哪一档」只能是「一类区」「二类区」「三类区」之一（写成 class1 / class2 / class3），现在填的是「no_such」"
        );
        for district in HpfDistrict::ALL {
            assert!(!district.label().is_empty());
        }
    }

    /// 十个键的参考值（`pay_rule::RULES` 里的 default）都要能解析——"按现行政策填入"填的就是它们。
    #[test]
    fn reference_values_parse() {
        for key in SOCIAL_KEYS {
            let Some(value) = pay_rule::default_value(key) else {
                continue;
            };
            parse_value(key, value).unwrap_or_else(|error| panic!("{key}: {error}"));
        }
    }

    // ---------- 按缴费月份装参数（resolve 的两分支） ----------

    /// 一版参数（没作废、没有说明；与 pay_rule 测试的同一写法）。
    fn rule(id: i64, key: &str, from: YearMonth, value: &str) -> PayRule {
        PayRule {
            id: crate::pay_model::PayRuleId(id),
            rule_key: key.to_string(),
            effective_from: from,
            value_text: value.to_string(),
            note: String::new(),
            voided: false,
        }
    }

    fn ym(year: i16, month: i8) -> YearMonth {
        YearMonth::new(year, month).expect("测试用的年月")
    }

    fn reference_social_rules(from: YearMonth) -> Vec<PayRule> {
        let mut rules = Vec::new();
        for (index, key) in SOCIAL_KEYS.iter().enumerate() {
            if let Some(value) = pay_rule::default_value(key) {
                rules.push(rule(index as i64 + 1, key, from, value));
            }
        }
        rules
    }

    #[test]
    fn no_social_versions_at_all_give_none() {
        let params = assemble(&[], ym(2027, 3)).expect("一个版本都没有不报错");
        assert_eq!(params, None, "旧快照、没启用的库走这一支");
    }

    #[test]
    fn partial_versions_still_give_none_but_bad_values_are_reported() {
        // 只存了养老一项：也是 None（不拿半套参数猜着算），已有的那一版照样要合法
        let rules = vec![rule(
            1,
            keys::RATE_PENSION,
            ym(2027, 1),
            r#"{"unit":"0.16","person":"0.08"}"#,
        )];
        assert_eq!(assemble(&rules, ym(2027, 3)), Ok(None));
        // 已有的那一版值坏了：整月报错，field 是键，文字指向缴费参数页
        let rules = vec![rule(
            1,
            keys::RATE_PENSION,
            ym(2027, 1),
            r#"{"unit":"1.6","person":"0.08"}"#,
        )];
        let error = assemble(&rules, ym(2027, 3)).expect_err("坏值藏不住");
        assert_eq!(error.field, Some(keys::RATE_PENSION));
        assert!(error.message.contains("缴费参数"), "{}", error.message);
        // 值不对的那一版作废了就和没有一样
        let mut voided = rule(1, keys::RATE_PENSION, ym(2027, 1), r#"{"unit":"1.6"}"#);
        voided.voided = true;
        assert_eq!(assemble(&[voided], ym(2027, 3)), Ok(None));
    }

    #[test]
    fn complete_versions_assemble_by_the_contribution_month() {
        let rules = reference_social_rules(ym(2027, 1));
        let params = assemble(&rules, ym(2027, 3))
            .expect("参考值都能解析")
            .expect("十个键都有版本");
        assert_eq!(params.hpf_district, HpfDistrict::Class1);
        assert_eq!(params.insurance_bounds.upper_cents, 2_201_700);
        assert_eq!(
            params
                .rates
                .get(SocialKind::Pension.as_str())
                .map(|rates| rates.person),
            Some(Some(dec("0.08")))
        );
        // 生效月份不晚于缴费月份的那一版管用：9 月起的新基数在 9 月生效、8 月还是旧的
        let mut rules = reference_social_rules(ym(2027, 1));
        rules.push(rule(
            90,
            keys::BASE_BOUNDS,
            ym(2027, 9),
            r#"{"upper":"23000.00","lower":"4500.00"}"#,
        ));
        let august = assemble(&rules, ym(2027, 8))
            .expect("取得到")
            .expect("齐全");
        assert_eq!(
            august.insurance_bounds.upper_cents, 2_201_700,
            "8 月还是旧基数"
        );
        let september = assemble(&rules, ym(2027, 9))
            .expect("取得到")
            .expect("齐全");
        assert_eq!(
            september.insurance_bounds.upper_cents, 2_300_000,
            "9 月用新基数"
        );
        // 缴费月份在版本生效之前、连一版都没有的：和没设置一样是 None
        assert_eq!(
            assemble(&reference_social_rules(ym(2028, 1)), ym(2027, 3)),
            Ok(None)
        );
    }
}
