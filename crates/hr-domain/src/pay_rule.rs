//! 带生效日期的工资规则参数（二期开发方案 2.4、3.3、3.5；领域分册 2.3）。
//!
//! 一个键可以有多版，每版带生效月份，存在 `pay_rule` 表里；这里不查库，由调用方把记录传进来。
//! 取值分两种归期：工资规则按工资月份、个税参数按税款所属期。次月发放的单位，1 月发出去的 12 月工资表
//! 要用旧的工资比例和新的个税参数（二期方案 5.8），所以不能一律按发放月份取。
//!
//! 这里只有四样东西：登记清单 [`RULES`]（键、名称、种类、归期、参考值）、校验（[`validate_rule`]）、
//! 按月份取值（[`effective`]、[`resolve`]）、结构化参数的"值文本 ⇄ 行"编解码（`parse_*` / `format_*`）。
//! 另有预扣率表的三个类型——定义在这里而不是 `tax` 模块，因为 [`PayRuleSet`] 里就有它。算薪只认
//! [`resolve`] 取齐的 [`PayRuleSet`]，不自己查表。

use std::collections::BTreeMap;

use jiff::civil::Date;
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::Value;

use crate::dates::{self, YearMonth};
use crate::error::DomainError;
use crate::money;
use crate::pay_model::{PayMonth, PayRule, RoundMethod, Rounding, TaxPeriod};

/// 全部参数的键（二期开发方案 3.5）。别的模块引用键时用这里的常量，不各处手写字符串。
pub mod keys {
    /// 固定工资比例。
    pub const FIXED_RATIO: &str = "pay.fixed_ratio";
    /// 绩效比例。
    pub const PERFORMANCE_RATIO: &str = "pay.performance_ratio";
    /// 预发比例。
    pub const ADVANCE_RATIO: &str = "pay.advance_ratio";
    /// 工会经费比例。
    pub const UNION_RATIO: &str = "pay.union_ratio";
    /// 工会经费基数取哪一项。
    pub const UNION_BASE: &str = "pay.union_base";
    /// 工会经费基数的取整。
    pub const UNION_ROUND_BASE: &str = "pay.union_round_base";
    /// 工会经费的取整。
    pub const UNION_ROUND_FEE: &str = "pay.union_round_fee";
    /// 不足月按什么折算。
    pub const PRORATION_BASIS: &str = "pay.proration_basis";
    /// 月计薪天数。
    pub const MONTH_PAID_DAYS: &str = "pay.month_paid_days";
    /// 法定节假日。
    pub const HOLIDAYS: &str = "pay.holidays";
    /// 几号发工资。
    pub const PAY_DAY: &str = "pay.pay_day";
    /// 发的是哪个月的工资。
    pub const PAY_MONTH_LAG: &str = "pay.pay_month_lag";
    /// 封账对比时"变化大"的阈值。
    pub const CLOSE_CHANGE_RATIO: &str = "pay.close_change_ratio";
    /// 减除费用标准（每月）。
    pub const BASIC_DEDUCTION: &str = "tax.basic_deduction";
    /// 预扣率表（工资薪金）。
    pub const WITHHOLDING_TABLE: &str = "tax.withholding_table";
    /// 专项附加扣除参考标准。
    pub const DEDUCTION_STANDARDS: &str = "tax.deduction_standards";
    /// 社保公积金的键都带这个前缀（二期第 2 步开发方案 1.3）：`is_for_calculation` 靠它把社保键
    /// 排除在"缺了就报错"的清单之外，缺版本走"参数没设置齐"的那条路。
    pub const SOCIAL_PREFIX: &str = "social.";
    /// 养老保险的费率（单位 / 个人）。
    pub const RATE_PENSION: &str = "social.rate_pension";
    /// 失业保险的费率。
    pub const RATE_UNEMPLOYMENT: &str = "social.rate_unemployment";
    /// 医疗保险的费率（昆明已并入生育）。
    pub const RATE_MEDICAL: &str = "social.rate_medical";
    /// 生育保险的费率（个人不缴；昆明已并入医保，拆分未核实）。
    pub const RATE_MATERNITY: &str = "social.rate_maternity";
    /// 工伤保险的费率（个人不缴；单位栏按本单位的行业费率录）。
    pub const RATE_INJURY: &str = "social.rate_injury";
    /// 公积金的缴存比例（单位与个人一致）。
    pub const RATE_HPF: &str = "social.rate_hpf";
    /// 四个社保险种共用的基数上下限。
    pub const BASE_BOUNDS: &str = "social.base_bounds";
    /// 公积金的基数上下限（上限加本单位的一个下限）。
    pub const HPF_BOUNDS: &str = "social.hpf_bounds";
    /// 大病医疗的固定加项（个人、单位）。
    pub const CRITICAL_ILLNESS: &str = "social.critical_illness";
    /// v0.1.0 的"本单位公积金下限用哪一档"。2026-12-27 起不再登记（公积金下限不分档），
    /// 只为读旧库留着：那时公积金上下限存着三个档位，见 `social::hpf_bounds_at`。
    pub const HPF_DISTRICT: &str = "social.hpf_district";
}

// 登记清单和错误文字共用一份名称，改名称时不会只改一处。
const LABEL_PAY_DAY: &str = "几号发工资";
const LABEL_PAY_MONTH_LAG: &str = "发的是哪个月的工资";
const LABEL_HOLIDAYS: &str = "法定节假日";
const LABEL_WITHHOLDING_TABLE: &str = "预扣率表（工资薪金）";
const LABEL_DEDUCTION_STANDARDS: &str = "专项附加扣除参考标准";

/// `pay.union_base` 的两个选项：(编码， 界面上的名称)。
pub const UNION_BASE_CHOICES: &[(&str, &str)] = &[
    (UnionBase::AFTER_TAX, "税后工资 T"),
    (UnionBase::GROSS, "应发工资 J"),
];
/// `pay.proration_basis` 的两个选项：(编码， 界面上的名称)。
pub const PRORATION_BASIS_CHOICES: &[(&str, &str)] = &[
    (ProrationBasis::PAID_DAYS, "在职计薪天数 ÷ 月计薪天数"),
    (ProrationBasis::CALENDAR_DAYS, "在职日历天数 ÷ 当月日历天数"),
];

/// 参数按哪一种月份取值（二期方案 5.8）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RuleScope {
    /// 工资规则：按工资月份（劳动对应的月份）取值。
    PayMonth,
    /// 个税参数：按税款所属期（钱实际发出去的那个月）取值。
    TaxPeriod,
    /// 社保参数：按缴费月份取值（二期第 2 步开发方案 1.2；总纲 2.4 明说第 2 步再加这种归期）。
    /// 缴费月份默认等于工资月份，要支持"缴费月份 ≠ 工资月份"再扩展。
    Contribution,
}

impl RuleScope {
    /// 界面上的名称。
    pub const fn label(self) -> &'static str {
        match self {
            Self::PayMonth => "工资月份",
            Self::TaxPeriod => "税款所属期",
            Self::Contribution => "缴费月份",
        }
    }
}

/// 参数取值的种类，决定界面上怎么编辑、[`validate_rule`] 按什么规则校验。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RuleKind {
    /// 比例：0 到 1 之间的十进制小数文本，最多 4 位小数（[`parse_ratio`]）。
    Ratio,
    /// 数值：整数或十进制小数文本，范围按各个键定（见 [`validate_rule`]）。
    Number,
    /// 金额：以元为单位的十进制文本，按 [`money::parse_cents`] 解析。
    Amount,
    /// 选择：必须是清单里的一个编码；每一项是（编码， 界面上的名称）。
    Choice(&'static [(&'static str, &'static str)]),
    /// 取整方式：[`Rounding`] 的七种存库文字之一（[`parse_rounding`]）。
    Rounding,
    /// 结构化：JSON 文本，值文本和行之间的编解码见本模块的 `parse_*` / `format_*`。
    Structured,
}

/// 一个参数在登记清单里的一项，和一期的 `params::ParamSpec` 同一种做法。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RuleSpec {
    /// 存库用的键。
    pub key: &'static str,
    /// 界面上的名称。
    pub label: &'static str,
    /// "按现行……填入"用的参考值；空串表示没有参考值（发薪日要由使用者定、节假日没有可填入的内容）。
    /// 只给"填入"按钮用，正式库里由使用者核对后保存（二期开发方案 1.5 第 1 条）。
    pub default: &'static str,
    /// 取值的种类。
    pub kind: RuleKind,
    /// 按哪一种月份取值。
    pub scope: RuleScope,
    /// 给使用者看的说明。
    pub description: &'static str,
}

/// 预扣率表（工资薪金）的参考值：预扣率表一的七级（二期方案 5.4）。写法就是 [`format_withholding_table`] 的规范写法。
pub const WITHHOLDING_TABLE_JSON: &str = r#"[{"up_to":"36000.00","rate":"0.03","quick_deduction":"0.00"},{"up_to":"144000.00","rate":"0.1","quick_deduction":"2520.00"},{"up_to":"300000.00","rate":"0.2","quick_deduction":"16920.00"},{"up_to":"420000.00","rate":"0.25","quick_deduction":"31920.00"},{"up_to":"660000.00","rate":"0.3","quick_deduction":"52920.00"},{"up_to":"960000.00","rate":"0.35","quick_deduction":"85920.00"},{"up_to":null,"rate":"0.45","quick_deduction":"181920.00"}]"#;

/// 专项附加扣除参考标准的参考值（二期方案 5.4 的那张表）。只给录入时提示和"填入"用，**不是上限**。
///
/// 大病医疗在年度汇算时据实扣除、没有每月的标准，`monthly` 是 `null`；它的编码 `serious_illness` 不在预置的
/// 字典「扣除项目」里（总纲 3.8 的清单没有这一项）。
pub const DEDUCTION_STANDARDS_JSON: &str = r#"[{"kind":"child_education","monthly":"2000.00","note":"每个子女每月"},{"kind":"infant_care","monthly":"2000.00","note":"每个婴幼儿每月；父母一方按 100% 扣除，或双方各按 50%"},{"kind":"continuing_education","monthly":"400.00","note":"学历（学位）继续教育每月；职业资格继续教育在取得证书的当年 3600.00 元"},{"kind":"housing_loan","monthly":"1000.00","note":"首套住房贷款利息，最长 240 个月"},{"kind":"housing_rent","monthly":"1500.00","note":"按城市分三档：1500.00 / 1100.00 / 800.00"},{"kind":"elderly_support","monthly":"3000.00","note":"独生子女每月；非独生子女与兄弟姐妹分摊，每人不超过 1500.00 元"},{"kind":"serious_illness","monthly":null,"note":"个人负担超过 15000.00 元的部分，在 80000.00 元限额内据实扣除；年度汇算时扣，不按月预扣"}]"#;

/// 全部参数，按总纲 3.5 的顺序（同时缺几项时，先报排在前的）。
///
/// 13 个工资规则按工资月份取值，3 个个税参数按税款所属期取值。参考值来自二期方案 5.3、5.4，
/// 其中政策类数值的现行有效性没有重新核对（总纲 1.6 第 3 条）。
pub const RULES: &[RuleSpec] = &[
    RuleSpec {
        key: keys::FIXED_RATIO,
        label: "固定工资比例",
        default: "0.40",
        kind: RuleKind::Ratio,
        scope: RuleScope::PayMonth,
        description: "固定工资 = 年度薪酬 × 固定工资比例 ÷ 12；不足整月的再乘折算系数。",
    },
    RuleSpec {
        key: keys::PERFORMANCE_RATIO,
        label: "绩效比例",
        default: "0.60",
        kind: RuleKind::Ratio,
        scope: RuleScope::PayMonth,
        description: "预发绩效 = 年度薪酬 × 绩效比例 × 预发比例 ÷ 12。",
    },
    RuleSpec {
        key: keys::ADVANCE_RATIO,
        label: "预发比例",
        default: "0.30",
        kind: RuleKind::Ratio,
        scope: RuleScope::PayMonth,
        description: "每月先发绩效比例的多少：预发绩效 = 年度薪酬 × 绩效比例 × 预发比例 ÷ 12。",
    },
    RuleSpec {
        key: keys::UNION_RATIO,
        label: "工会经费比例",
        default: "0.005",
        kind: RuleKind::Ratio,
        scope: RuleScope::PayMonth,
        description: "工会经费 = 取整后的基数 × 这个比例，再按「工会经费的取整」取整。现行表的做法，待书面确认。",
    },
    RuleSpec {
        key: keys::UNION_BASE,
        label: "工会经费基数取哪一项",
        default: UnionBase::AFTER_TAX,
        kind: RuleKind::Choice(UNION_BASE_CHOICES),
        scope: RuleScope::PayMonth,
        description: "工会经费的基数取税后工资 T 还是应发工资 J；取哪一项，都先按「工会经费基数的取整」取整。",
    },
    RuleSpec {
        key: keys::UNION_ROUND_BASE,
        label: "工会经费基数的取整",
        default: Rounding::TenYuan(RoundMethod::HalfUp).as_str(),
        kind: RuleKind::Rounding,
        scope: RuleScope::PayMonth,
        description: "乘比例之前，基数先取整到什么单位、怎么取整。",
    },
    RuleSpec {
        key: keys::UNION_ROUND_FEE,
        label: "工会经费的取整",
        default: Rounding::Yuan(RoundMethod::HalfUp).as_str(),
        kind: RuleKind::Rounding,
        scope: RuleScope::PayMonth,
        description: "基数乘比例之后，工会经费取整到什么单位、怎么取整。",
    },
    RuleSpec {
        key: keys::PRORATION_BASIS,
        label: "不足月按什么折算",
        default: ProrationBasis::PAID_DAYS,
        kind: RuleKind::Choice(PRORATION_BASIS_CHOICES),
        scope: RuleScope::PayMonth,
        description: "月中入职、离职的人，发放项乘折算系数：按在职计薪天数 ÷ 月计薪天数，或按在职日历天数 ÷ 当月日历天数。",
    },
    RuleSpec {
        key: keys::MONTH_PAID_DAYS,
        label: "月计薪天数",
        default: "21.75",
        kind: RuleKind::Number,
        scope: RuleScope::PayMonth,
        description: "只在按在职计薪天数折算时用到；国家规定是 21.75 天。",
    },
    RuleSpec {
        key: keys::HOLIDAYS,
        label: LABEL_HOLIDAYS,
        default: "",
        kind: RuleKind::Structured,
        scope: RuleScope::PayMonth,
        description: "使用者录入的全部法定节假日，算在职计薪天数时把它们算上。和其他参数一样带生效月份，换一份清单就是新的一版；还没有设置过时按没有节假日处理。",
    },
    RuleSpec {
        key: keys::PAY_DAY,
        label: LABEL_PAY_DAY,
        default: "",
        kind: RuleKind::Number,
        scope: RuleScope::PayMonth,
        description: "几号发工资，1 到 31，31 表示月末。要和「发的是哪个月的工资」一起设置，新建工资月份时才带得出计划发放日期。",
    },
    RuleSpec {
        key: keys::PAY_MONTH_LAG,
        label: LABEL_PAY_MONTH_LAG,
        default: "",
        kind: RuleKind::Number,
        scope: RuleScope::PayMonth,
        description: "0 是当月发当月的工资，1 是次月发上个月的工资。和「几号发工资」一起决定新建工资月份时带出的计划发放日期，税款所属期再跟着发放日期带出。",
    },
    RuleSpec {
        key: keys::CLOSE_CHANGE_RATIO,
        label: "封账对比时「变化大」的阈值",
        default: "0.10",
        kind: RuleKind::Ratio,
        scope: RuleScope::PayMonth,
        description: "封账确认框把本月和上个月的各项合计并排显示，某一项的变化达到这个比例的标黄。只管标黄，不影响计算；没有设置过时按 0.10 算。",
    },
    RuleSpec {
        key: keys::BASIC_DEDUCTION,
        label: "减除费用标准（每月）",
        default: "5000.00",
        kind: RuleKind::Amount,
        scope: RuleScope::TaxPeriod,
        description: "累计减除费用 = 它 × 任职受雇月份数。",
    },
    RuleSpec {
        key: keys::WITHHOLDING_TABLE,
        label: LABEL_WITHHOLDING_TABLE,
        default: WITHHOLDING_TABLE_JSON,
        kind: RuleKind::Structured,
        scope: RuleScope::TaxPeriod,
        description: "每一级：上限、预扣率、速算扣除数；最后一级没有上限。累计预扣预缴应纳税所得额 × 预扣率 − 速算扣除数。",
    },
    RuleSpec {
        key: keys::DEDUCTION_STANDARDS,
        label: LABEL_DEDUCTION_STANDARDS,
        default: DEDUCTION_STANDARDS_JSON,
        kind: RuleKind::Structured,
        scope: RuleScope::TaxPeriod,
        description: "录入扣除时的提示和「按现行政策填入」用的参考标准，不是上限（大病医疗据实扣除、租金分城市）。",
    },
    // ---------- 社保公积金（二期第 2 步开发方案 1.3） ----------
    // 全部按缴费月份取值；参考值是昆明的公开数据（docs/phase2-step2/kunming-reference.md），
    // 可信度分级照原文写在各键的说明里，正式使用前由经办人核对录入。
    // 这些键不在 is_for_calculation 里：一个版本都没有不算错（calculation_versions 不看它们），
    // 由 resolve 调 social::assemble 单独走"没设置齐 → 让人算不出来"的那条路。
    RuleSpec {
        key: keys::RATE_PENSION,
        label: "养老保险费率",
        default: r#"{"unit":"0.16","person":"0.08"}"#,
        kind: RuleKind::Structured,
        scope: RuleScope::Contribution,
        description: "单位 16%、个人 8%（已核对原文：昆明本地宝 2026 年汇总，综合自云南人社）。留空的栏表示还没设置。",
    },
    RuleSpec {
        key: keys::RATE_UNEMPLOYMENT,
        label: "失业保险费率",
        default: r#"{"unit":"0.007","person":"0.003"}"#,
        kind: RuleKind::Structured,
        scope: RuleScope::Contribution,
        description: "单位 0.7%、个人 0.3%（数值已核对原文；云南省 2026 年的延续文件未查到，据实核对后录入）。",
    },
    RuleSpec {
        key: keys::RATE_MEDICAL,
        label: "医疗保险费率",
        default: r#"{"unit":"0.099","person":"0.02"}"#,
        kind: RuleKind::Structured,
        scope: RuleScope::Contribution,
        description: "单位 9.9%（含生育）、个人 2%（只见于搜索摘要；9.9% 里生育占多少未核实）。生育已并入医保。",
    },
    RuleSpec {
        key: keys::RATE_MATERNITY,
        label: "生育保险费率",
        default: r#"{"unit":"0","person":"0"}"#,
        kind: RuleKind::Structured,
        scope: RuleScope::Contribution,
        description: "昆明已把生育并入医保（参考值 0）；个人不缴。单位费率如单独征缴，按本地的文件改这一栏。",
    },
    RuleSpec {
        key: keys::RATE_INJURY,
        label: "工伤保险费率",
        default: r#"{"unit":"","person":"0"}"#,
        kind: RuleKind::Structured,
        scope: RuleScope::Contribution,
        description: "个人不缴；单位按本单位的行业基准费率录（0.2%～1.9%，云人社发〔2024〕2 号；本单位值未核实）。单位栏留空时缴费明细的单位部分写\"未设置\"。",
    },
    RuleSpec {
        key: keys::RATE_HPF,
        label: "公积金缴存比例",
        default: r#"{"rate":""}"#,
        kind: RuleKind::Structured,
        scope: RuleScope::Contribution,
        description: "单位与职工一致，5%～12% 由单位自主申报（区间见于搜索摘要；本单位执行的值未核实）。留空表示还没设置，留空时算不出个人部分。",
    },
    RuleSpec {
        key: keys::BASE_BOUNDS,
        label: "社保缴费基数上下限",
        default: r#"{"upper":"22017.00","lower":"4403.00"}"#,
        kind: RuleKind::Structured,
        scope: RuleScope::Contribution,
        description: "养老、失业、医疗（含生育）、工伤共用一套。参考值自 2026 年度起（云人社发〔2026〕8 号，已核对原文）；养老、失业、工伤的起算日原文没有写，生效月份由使用者填。",
    },
    RuleSpec {
        key: keys::HPF_BOUNDS,
        label: "公积金缴存基数上下限",
        default: r#"{"upper":"32543.00","lower":"2270.00"}"#,
        kind: RuleKind::Structured,
        scope: RuleScope::Contribution,
        description: "下限填本单位的那一个数。参考值是昆明的：自 2026-09-01 起（已核对原文）上限 32,543.00，下限取一类区（五华、盘龙、西山、官渡、呈贡、晋宁、安宁市、嵩明县）的 2,270.00——昆明的下限跟着最低工资标准的区类走，二类区 2,120.00、三类区 1,970.00，按本单位所在区类填；别的城市按当地公布的数填。年初到 8 月底的旧数（上限 32,470.00、一类区下限 2,170.00）另存一条自 2026-01 起的记录。",
    },
    RuleSpec {
        key: keys::CRITICAL_ILLNESS,
        label: "大病医疗固定加项",
        default: r#"{"unit":"37.70","person":"1.00"}"#,
        kind: RuleKind::Structured,
        scope: RuleScope::Contribution,
        description: "个人每月 1.00 元、单位 37.70 元（2021 年标准，只见于搜索摘要；现行标准未核实）。个人部分每月另加、不乘基数；单位部分只在缴费明细表出现。",
    },
];

/// 按键找参数的登记信息；没登记过的键是 `None`。
pub fn spec(key: &str) -> Option<&'static RuleSpec> {
    RULES.iter().find(|spec| spec.key == key)
}

/// 登记过的键；没登记过时报"没有名为「…」的工资规则参数"。
fn known(key: &str) -> Result<&'static RuleSpec, DomainError> {
    spec(key).ok_or_else(|| DomainError::general(format!("没有名为「{key}」的工资规则参数")))
}

/// 参数的参考值，给"按现行……填入"的按钮用；没有参考值的键（发薪日两项、法定节假日）是 `None`。
pub fn default_value(key: &str) -> Option<&'static str> {
    spec(key)
        .map(|spec| spec.default)
        .filter(|default| !default.is_empty())
}

/// 比例最多几位小数。
const RATIO_DECIMALS: u32 = 4;
/// 月计薪天数不会超过任何一个月的天数。
const MAX_MONTH_PAID_DAYS: i64 = 31;
/// 发薪日最大的日子：31 表示月末。
const MAX_PAY_DAY: u8 = 31;
/// 次月发放：发的是上个月的工资。
const MAX_PAY_MONTH_LAG: u8 = 1;

// ---------- 取好之后装成的类型 ----------

/// 工会经费的基数取哪一项：税后工资 T / 应发工资 J。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UnionBase {
    /// 税后工资 T。
    AfterTax,
    /// 应发工资 J。
    Gross,
}

impl UnionBase {
    /// 存库文字：按税后工资 T。
    pub const AFTER_TAX: &'static str = "after_tax";
    /// 存库文字：按应发工资 J。
    pub const GROSS: &'static str = "gross";

    /// 严格地认存库文字；认不出来是 `None`，不兜底。
    pub fn from_code(code: &str) -> Option<Self> {
        match code {
            Self::AFTER_TAX => Some(Self::AfterTax),
            Self::GROSS => Some(Self::Gross),
            _ => None,
        }
    }

    /// 存库文字。
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::AfterTax => Self::AFTER_TAX,
            Self::Gross => Self::GROSS,
        }
    }
}

/// 工会经费的规则：基数先按 `round_base` 取整，乘 `ratio`，再按 `round_fee` 取整（二期方案 5.3）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UnionRule {
    /// 工会经费比例。
    pub ratio: Decimal,
    /// 基数取哪一项。
    pub base: UnionBase,
    /// 基数的取整。
    pub round_base: Rounding,
    /// 工会经费的取整。
    pub round_fee: Rounding,
}

/// 不足月按什么折算（二期方案 5.3、问题 1）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProrationBasis {
    /// 在职计薪天数 ÷ 月计薪天数。
    PaidDays,
    /// 在职日历天数 ÷ 当月日历天数。
    CalendarDays,
}

impl ProrationBasis {
    /// 存库文字：按在职计薪天数 ÷ 月计薪天数。
    pub const PAID_DAYS: &'static str = "paid_days";
    /// 存库文字：按在职日历天数 ÷ 当月日历天数。
    pub const CALENDAR_DAYS: &'static str = "calendar_days";

    /// 严格地认存库文字；认不出来是 `None`，不兜底。
    pub fn from_code(code: &str) -> Option<Self> {
        match code {
            Self::PAID_DAYS => Some(Self::PaidDays),
            Self::CALENDAR_DAYS => Some(Self::CalendarDays),
            _ => None,
        }
    }

    /// 存库文字。
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::PaidDays => Self::PAID_DAYS,
            Self::CalendarDays => Self::CALENDAR_DAYS,
        }
    }
}

/// 不足月折算的规则。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProrationRule {
    /// 按什么折算。
    pub basis: ProrationBasis,
    /// 月计薪天数；只在 `basis` 是 [`ProrationBasis::PaidDays`] 时用到，按日历天数折算而没有这个参数时是 0。
    pub month_paid_days: Decimal,
}

/// 预扣率表的一级：累计预扣预缴应纳税所得额不超过 `up_to_cents` 的，按 `rate` 预扣、减 `quick_deduction_cents`。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WithholdingBracket {
    /// 这一级的上限；最后一级没有上限，是 `None`。
    pub up_to_cents: Option<i64>,
    /// 预扣率。
    pub rate: Decimal,
    /// 速算扣除数。
    pub quick_deduction_cents: i64,
}

/// 预扣率表（工资薪金所得适用）：各级按上限从小到大排，最后一级没有上限。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WithholdingTable {
    /// 各级。
    pub brackets: Vec<WithholdingBracket>,
}

/// 算一个个税税款所属期要用的个税参数。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TaxParams {
    /// 减除费用标准（每月）。
    pub basic_deduction_cents: i64,
    /// 预扣率表。
    pub table: WithholdingTable,
}

/// 算一个工资月份要用的全部参数，已按各自的归期取好（由 [`resolve`] 装成；计算只认它，不自己查表）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PayRuleSet {
    /// 固定工资比例。
    pub fixed_ratio: Decimal,
    /// 绩效比例。
    pub performance_ratio: Decimal,
    /// 预发比例。
    pub advance_ratio: Decimal,
    /// 工会经费的规则。
    pub union_fee: UnionRule,
    /// 不足月折算的规则。
    pub proration: ProrationRule,
    /// 法定节假日，从小到大、去过重；没有任何版本时是空清单。
    pub holidays: Vec<Date>,
    /// 个税参数（按税款所属期取的）。
    pub tax: TaxParams,
    /// 封账确认框里"变化大"的阈值；只给封账对比用，计算不读它。没有任何版本时是参考值 0.10。
    pub close_change_ratio: Decimal,
    /// 社保公积金的参数（按缴费月份取的；二期第 2 步开发方案 1.2）。
    /// 九个 `social.*` 键一个版本都没有（或没存齐）时是 `None`——第 4.5 步对每个计发的人记一条
    /// "算不出来"，而不是整月炸掉。它是后来加的字段，旧快照的参数里没有社保键，读到 `None`。
    pub social: Option<crate::social::SocialParams>,
}

// ---------- 校验 ----------

/// 登记过的键的校验：值先去掉首尾空白，再按这个键的种类校验。不合规矩时 `field` 是键，文字说清是哪一项、怎么改；
/// 键没登记过也报错。
///
/// 比例：0 到 1 之间、最多 4 位小数；`pay.pay_day`：1 到 31 的整数；`pay.pay_month_lag`：0 或 1；
/// `pay.month_paid_days`：大于 0、不超过 31、最多 4 位小数；金额：认得、不小于 0；选择：清单里的编码；
/// 取整方式：七种写法之一；结构化的三个键：调对应的 `parse_*`。
pub fn validate_rule(key: &str, value: &str) -> Result<(), DomainError> {
    let spec = known(key)?;
    let value = value.trim();
    match spec.kind {
        RuleKind::Ratio => ratio_value(spec, value).map(|_| ()),
        RuleKind::Number => match spec.key {
            keys::PAY_DAY => pay_day_value(spec, value).map(|_| ()),
            keys::PAY_MONTH_LAG => pay_month_lag_value(spec, value).map(|_| ()),
            keys::MONTH_PAID_DAYS => month_paid_days_value(spec, value).map(|_| ()),
            _ => Err(DomainError::general(format!(
                "「{}」的数值校验还没有写，请交给开发人员处理",
                spec.label
            ))),
        },
        RuleKind::Amount => amount_value(spec, value).map(|_| ()),
        RuleKind::Choice(options) => choice_value(spec, options, value).map(|_| ()),
        RuleKind::Rounding => rounding_value(spec, value).map(|_| ()),
        RuleKind::Structured => match spec.key {
            keys::WITHHOLDING_TABLE => parse_withholding_table(value).map(|_| ()),
            keys::DEDUCTION_STANDARDS => parse_deduction_standards(value).map(|_| ()),
            keys::HOLIDAYS => parse_holidays(value).map(|_| ()),
            // 社保的五个费率键和三个结构化键（解析、校验都在 social 模块，这里的匹配只是分发）
            keys::RATE_PENSION => crate::social::parse_social_rates(
                spec.key,
                value,
                crate::pay_model::SocialKind::Pension,
            )
            .map(|_| ()),
            keys::RATE_UNEMPLOYMENT => crate::social::parse_social_rates(
                spec.key,
                value,
                crate::pay_model::SocialKind::Unemployment,
            )
            .map(|_| ()),
            keys::RATE_MEDICAL => crate::social::parse_social_rates(
                spec.key,
                value,
                crate::pay_model::SocialKind::Medical,
            )
            .map(|_| ()),
            keys::RATE_MATERNITY => crate::social::parse_social_rates(
                spec.key,
                value,
                crate::pay_model::SocialKind::Maternity,
            )
            .map(|_| ()),
            keys::RATE_INJURY => crate::social::parse_social_rates(
                spec.key,
                value,
                crate::pay_model::SocialKind::Injury,
            )
            .map(|_| ()),
            keys::RATE_HPF => crate::social::parse_social_rates(
                spec.key,
                value,
                crate::pay_model::SocialKind::Hpf,
            )
            .map(|_| ()),
            keys::BASE_BOUNDS => crate::social::parse_social_bounds(spec.key, value).map(|_| ()),
            keys::HPF_BOUNDS => crate::social::parse_social_hpf_bounds(spec.key, value).map(|_| ()),
            keys::CRITICAL_ILLNESS => {
                crate::social::parse_critical_illness(spec.key, value).map(|_| ())
            }
            _ => Err(DomainError::general(format!(
                "「{}」的结构化值还没有解析办法，请交给开发人员处理",
                spec.label
            ))),
        },
    }
}

/// 这个键的错：`field` 是键，文字带上键的名称。
fn problem(spec: &RuleSpec, detail: impl std::fmt::Display) -> DomainError {
    DomainError::new(spec.key, format!("「{}」{detail}", spec.label))
}

/// 比例文本 → 数：`Decimal::from_str_exact` 认得出、不小于 0、不大于 1、去掉尾零后最多 4 位小数
/// （上限 1 是领域分册定的：比例都是"占年薪的比例""占基数的比例"，没有超过 100% 的道理）。
pub fn parse_ratio(text: &str) -> Result<Decimal, DomainError> {
    const HINT: &str = "要写成 0 到 1 之间的数，最多 4 位小数，例如 0.40";
    let text = text.trim();
    let Some(value) = decimal_text(text) else {
        return Err(DomainError::general(format!(
            "「{text}」不是数（只认 0.40 这样由数字和小数点组成的写法），{HINT}"
        )));
    };
    if value < Decimal::ZERO || value > Decimal::ONE {
        return Err(DomainError::general(format!(
            "{HINT}（现在填的是「{text}」）"
        )));
    }
    let places = decimal_places(value);
    if places > RATIO_DECIMALS {
        return Err(DomainError::general(format!(
            "{HINT}（现在是 {places} 位小数）"
        )));
    }
    Ok(value)
}

/// 取整方式文本 → 取整方式：去掉首尾空白后只认七个存库写法（`cent`、`yuan:half_up`……）。
/// 不兜底——这是使用者正在填的值，填错了要当场告诉他。
pub fn parse_rounding(text: &str) -> Result<Rounding, DomainError> {
    let text = text.trim();
    Rounding::from_text(text).ok_or_else(|| {
        DomainError::general(format!(
            "取整方式「{text}」认不出，只能是到分、到元、到十元各配四舍五入、向下、向上这七种写法之一（存库写成 yuan:half_up 这样）"
        ))
    })
}

/// 只认"可选的负号、整数部分、可选的小数点加小数部分"这一种写法，再交给 `Decimal::from_str_exact`。
///
/// `from_str_exact` 另外还认 `+0.5`、`0.4_0`、`.5`、`5.`（本机 rust_decimal 1.43.0 实测），这些写法原样存进库里、
/// 以后各处显示出来的都是怪样子，所以先挡住；`1e-2`、`NaN` 它本来就不认，不用另拦。认出来一律保留原样的小数位。
/// 首尾空白先去掉，不影响小数位。
fn decimal_text(text: &str) -> Option<Decimal> {
    let text = text.trim();
    let unsigned = text.strip_prefix('-').unwrap_or(text);
    let digits = |part: &str| !part.is_empty() && part.bytes().all(|byte| byte.is_ascii_digit());
    let mut parts = unsigned.split('.');
    let whole = parts.next()?;
    let well_formed = match parts.next() {
        None => digits(whole),
        Some(fraction) => digits(whole) && digits(fraction) && parts.next().is_none(),
    };
    if !well_formed {
        return None;
    }
    Decimal::from_str_exact(text).ok()
}

/// 去掉尾零之后有几位小数：`0.40000` 算 1 位，`0.12345` 算 5 位。
fn decimal_places(value: Decimal) -> u32 {
    value.normalize().scale()
}

// 下面各个"文本 → 值"的解析函数（连同它们调用的 parse_ratio、parse_rounding、decimal_text、money::parse_cents）
// 都自己容忍首尾空白，和 validate_rule、resolve 两个入口的做法一致。校验先去了空白再认；取值时要是拿原文来认，
// 库里存的值多一个空格就会"校验通过、算工资却报错"。哪一层漏了去空白结果都一样，错误文字里显示的也是去过空白的值。

fn ratio_value(spec: &RuleSpec, value: &str) -> Result<Decimal, DomainError> {
    parse_ratio(value).map_err(|error| problem(spec, &error.message))
}

fn rounding_value(spec: &RuleSpec, value: &str) -> Result<Rounding, DomainError> {
    parse_rounding(value).map_err(|error| problem(spec, format!("的{}", error.message)))
}

/// 选择项：值（去了首尾空白）必须正好是清单里的一个编码。返回那个编码。
fn choice_value<'a>(
    spec: &RuleSpec,
    options: &'a [(&'a str, &'a str)],
    value: &str,
) -> Result<&'a str, DomainError> {
    let value = value.trim();
    options
        .iter()
        .map(|(code, _)| *code)
        .find(|code| *code == value)
        .ok_or_else(|| {
            let names: Vec<String> = options
                .iter()
                .map(|(_, label)| format!("「{label}」"))
                .collect();
            problem(spec, format!("只能是{}", names.join("或")))
        })
}

fn union_base_value(spec: &RuleSpec, value: &str) -> Result<UnionBase, DomainError> {
    choice_value(spec, UNION_BASE_CHOICES, value)
        .and_then(|code| UnionBase::from_code(code).ok_or_else(|| problem(spec, "认不出")))
}

fn proration_basis_value(spec: &RuleSpec, value: &str) -> Result<ProrationBasis, DomainError> {
    choice_value(spec, PRORATION_BASIS_CHOICES, value)
        .and_then(|code| ProrationBasis::from_code(code).ok_or_else(|| problem(spec, "认不出")))
}

/// 几号发工资：1 到 31 的整数，31 表示月末。
fn pay_day_value(spec: &RuleSpec, value: &str) -> Result<u8, DomainError> {
    value
        .trim()
        .parse::<u8>()
        .ok()
        .filter(|day| (1..=MAX_PAY_DAY).contains(day))
        .ok_or_else(|| {
            problem(
                spec,
                format!(
                    "要写成 1 到 {MAX_PAY_DAY} 的整数（{MAX_PAY_DAY} 表示月末），现在填的是「{}」",
                    value.trim()
                ),
            )
        })
}

/// 发的是哪个月的工资：0 当月发当月，1 次月发上月。
fn pay_month_lag_value(spec: &RuleSpec, value: &str) -> Result<u8, DomainError> {
    value
        .trim()
        .parse::<u8>()
        .ok()
        .filter(|lag| *lag <= MAX_PAY_MONTH_LAG)
        .ok_or_else(|| {
            problem(
                spec,
                format!(
                    "只能是 0 或 {MAX_PAY_MONTH_LAG}：0 是当月发当月，{MAX_PAY_MONTH_LAG} 是次月发上月，现在填的是「{}」",
                    value.trim()
                ),
            )
        })
}

/// 月计薪天数：大于 0、不超过 31、最多 4 位小数（月计薪天数不会超过任何一个月的天数）。
fn month_paid_days_value(spec: &RuleSpec, value: &str) -> Result<Decimal, DomainError> {
    const HINT: &str = "要大于 0、不超过 31，最多 4 位小数，例如 21.75";
    let value = value.trim();
    let parsed =
        decimal_text(value).ok_or_else(|| problem(spec, format!("的「{value}」不是数，{HINT}")))?;
    if parsed <= Decimal::ZERO || parsed > Decimal::from(MAX_MONTH_PAID_DAYS) {
        return Err(problem(spec, format!("{HINT}（现在填的是「{value}」）")));
    }
    let places = decimal_places(parsed);
    if places > RATIO_DECIMALS {
        return Err(problem(spec, format!("{HINT}（现在是 {places} 位小数）")));
    }
    Ok(parsed)
}

/// 金额：`money::parse_cents` 认得、不是空白、不小于 0。返回"分"。
fn amount_value(spec: &RuleSpec, value: &str) -> Result<i64, DomainError> {
    const HINT: &str = "要写成金额，例如 5000.00";
    match money::parse_cents(value) {
        Ok(Some(cents)) if cents >= 0 => Ok(cents),
        Ok(Some(_)) => Err(problem(
            spec,
            format!("不能是负数，{HINT}（现在填的是「{value}」）"),
        )),
        Ok(None) | Err(_) => Err(problem(spec, format!("{HINT}（现在填的是「{value}」）"))),
    }
}

// ---------- 按月份取值 ----------

/// 生效月份不晚于 `month` 的最新一条未作废记录；`month` 是哪种月份由 `spec(key).scope` 决定，调用方负责换算。
///
/// 生效月份相同（库里不该有）时取 `id` 大的，结果才是确定的。一条都没有（包括键没登记过）是 `None`。
/// 作废的版本跳过——作废一版之后取值回到前一版。
pub fn effective<'a>(rules: &'a [PayRule], key: &str, month: YearMonth) -> Option<&'a PayRule> {
    rules
        .iter()
        .filter(|rule| rule.rule_key == key && !rule.voided && rule.effective_from <= month)
        .max_by_key(|rule| (rule.effective_from, rule.id))
}

/// 一版的值文本，去掉首尾空白之后的样子。校验（[`validate_rule`]）先去了空白再认，所以取值、判断"是不是按日历天数
/// 折算"这些地方也都只认这一份：输入框里多打的空格不会让"校验通过、算工资却报错"。原文本只在
/// [`resolved_versions`] 里原样带出。
fn value_text(rule: &PayRule) -> &str {
    rule.value_text.trim()
}

/// 这个键按它的归期取值时，对应的是哪一个年月。缴费月份默认等于工资月份（二期方案 5.8），
/// 所以 `Contribution` 也映射到工资月份；要支持"缴费月份 ≠ 工资月份"再扩展。
fn month_of(scope: RuleScope, month: PayMonth, tax_period: TaxPeriod) -> YearMonth {
    match scope {
        RuleScope::PayMonth | RuleScope::Contribution => month.0,
        RuleScope::TaxPeriod => tax_period.0,
    }
}

/// 算一个月要用到的键：`RULES` 里除了发薪日两项和专项附加扣除参考标准之外的 13 个工资、个税键。
/// 社保的九个键**不在其中**（二期第 2 步开发方案 1.2）：缺版本不报"还没有设置"，
/// 由 `resolve` 调 [`crate::social::assemble`] 走"参数没设置齐 → 让人算不出来"的那条路。
fn is_for_calculation(key: &str) -> bool {
    !matches!(
        key,
        keys::PAY_DAY | keys::PAY_MONTH_LAG | keys::DEDUCTION_STANDARDS
    ) && !key.starts_with(keys::SOCIAL_PREFIX)
}

/// 某个键一版都没有时要不要放过：`pay.holidays` 当空清单、`pay.close_change_ratio` 取参考值、
/// `pay.month_paid_days` 只在按在职计薪天数折算时才要有（总纲 3.3 的两个例外和一个条件）。
fn missing_is_allowed(key: &str, found: &BTreeMap<&'static str, &PayRule>) -> bool {
    match key {
        keys::HOLIDAYS | keys::CLOSE_CHANGE_RATIO => true,
        keys::MONTH_PAID_DAYS => {
            // 折算方式排在月计薪天数前面（RULES 的顺序），这里已经取到并校验过。用 resolve 同一个解析函数来判断，
            // 两处对"是不是按日历天数折算"的认定才不会不一样
            known(keys::PRORATION_BASIS)
                .ok()
                .zip(found.get(keys::PRORATION_BASIS))
                .and_then(|(spec, rule)| proration_basis_value(spec, value_text(rule)).ok())
                == Some(ProrationBasis::CalendarDays)
        }
        _ => false,
    }
}

/// [`resolve`] 和 [`resolved_versions`] 共用的那一步：按 `RULES` 的顺序把计算要用的键各取一版（按各自的归期取
/// "不晚于"的最新一版）并校验，返回"键 → 那一版"。两个函数共用它，取的批次才不会不一样。
///
/// 一版都没有时按 [`missing_is_allowed`] 处理；其余的键缺了报"还没有设置「××」，请到工资规则里填入并核对"——
/// 同时缺几项只报 `RULES` 顺序里的第一项。取到的版本再校验一遍：库里存的值可能是没校验就存进去的（或者被改过）。
fn calculation_versions(
    rules: &[PayRule],
    month: PayMonth,
    tax_period: TaxPeriod,
) -> Result<BTreeMap<&'static str, &PayRule>, DomainError> {
    let mut found: BTreeMap<&'static str, &PayRule> = BTreeMap::new();
    for spec in RULES {
        if !is_for_calculation(spec.key) {
            continue;
        }
        let Some(rule) = effective(rules, spec.key, month_of(spec.scope, month, tax_period)) else {
            if missing_is_allowed(spec.key, &found) {
                continue;
            }
            return Err(DomainError::new(
                spec.key,
                format!("还没有设置「{}」，请到工资规则里填入并核对", spec.label),
            ));
        };
        if let Err(problem) = validate_rule(spec.key, value_text(rule)) {
            return Err(DomainError::new(
                spec.key,
                format!(
                    "「{}」自 {} 起的那一版，值「{}」不对：{}；请到工资规则里改正",
                    spec.label,
                    rule.effective_from.display(),
                    value_text(rule),
                    problem.message
                ),
            ));
        }
        found.insert(spec.key, rule);
    }
    Ok(found)
}

/// 没有任何版本时 `pay.close_change_ratio` 的取值：参考值本身。参考值合不合规矩由
/// `reference_values_pass_their_own_validation` 那个测试盯着，这里只是不猜、不兜底成别的数。
fn reference_ratio(spec: &RuleSpec) -> Result<Decimal, DomainError> {
    ratio_value(spec, spec.default).map_err(|error| {
        DomainError::general(format!("参数参考值不对（程序的问题）：{}", error.message))
    })
}

/// 按工资月份和税款所属期把 RULES 里"计算要用"的键一次取齐；缺哪一项就报错说明去哪里填。
///
/// 不按"缺了就报错"处理的有三个（总纲 3.3）：
/// - `pay.holidays` 没有任何版本时当成空清单——使用者没有节假日可录时也要能算工资；
/// - `pay.close_change_ratio` 没有任何版本时取参考值（[`default_value`]，现值 0.10）——它只影响封账确认框的标黄，
///   正式库的使用者没点"填入"之前也必须能算工资、能封账。封账对比用的阈值就取自同一个月 `resolve` 的结果，不另取；
/// - `pay.month_paid_days` 只在折算方式是 `paid_days` 时才要有；按日历天数折算时可以没有，那时它是 0（不会被读）。
pub fn resolve(
    rules: &[PayRule],
    month: PayMonth,
    tax_period: TaxPeriod,
) -> Result<PayRuleSet, DomainError> {
    let found = calculation_versions(rules, month, tax_period)?;
    // 取到的版本上面都校验过，下面的解析只是在把文本变成数；真解析不了也按校验的文字报，带着键和名称。
    // 认的和校验认的是同一份去过空白的文本（value_text），错误文字里显示的也是它
    let value = |key: &str| found.get(key).copied().map_or("", value_text);
    let ratio_of = |key: &str| ratio_value(known(key)?, value(key));
    let rounding_of = |key: &str| rounding_value(known(key)?, value(key));
    let month_paid_days = match found.get(keys::MONTH_PAID_DAYS) {
        Some(rule) => month_paid_days_value(known(keys::MONTH_PAID_DAYS)?, value_text(rule))?,
        None => Decimal::ZERO,
    };
    let holidays = match found.get(keys::HOLIDAYS) {
        Some(rule) => parse_holidays(value_text(rule))?,
        None => Vec::new(),
    };
    let close_change_ratio = match found.get(keys::CLOSE_CHANGE_RATIO) {
        Some(rule) => ratio_value(known(keys::CLOSE_CHANGE_RATIO)?, value_text(rule))?,
        None => reference_ratio(known(keys::CLOSE_CHANGE_RATIO)?)?,
    };
    // 社保参数按缴费月份（默认等于工资月份）单独取齐：一个版本都没有（或没存齐）是 None，
    // 有版本但值不对在这里报错（field 是键，文字指向缴费参数页）——二期第 2 步开发方案 1.2 的两分支
    let social = crate::social::assemble(rules, month.0)?;
    Ok(PayRuleSet {
        fixed_ratio: ratio_of(keys::FIXED_RATIO)?,
        performance_ratio: ratio_of(keys::PERFORMANCE_RATIO)?,
        advance_ratio: ratio_of(keys::ADVANCE_RATIO)?,
        union_fee: UnionRule {
            ratio: ratio_of(keys::UNION_RATIO)?,
            base: union_base_value(known(keys::UNION_BASE)?, value(keys::UNION_BASE))?,
            round_base: rounding_of(keys::UNION_ROUND_BASE)?,
            round_fee: rounding_of(keys::UNION_ROUND_FEE)?,
        },
        proration: ProrationRule {
            basis: proration_basis_value(
                known(keys::PRORATION_BASIS)?,
                value(keys::PRORATION_BASIS),
            )?,
            month_paid_days,
        },
        holidays,
        tax: TaxParams {
            basic_deduction_cents: amount_value(
                known(keys::BASIC_DEDUCTION)?,
                value(keys::BASIC_DEDUCTION),
            )?,
            table: parse_withholding_table(value(keys::WITHHOLDING_TABLE))?,
        },
        close_change_ratio,
        social,
    })
}

/// 和 [`resolve`] 取的是同一批版本，返回"键 → (生效月份, 值文本)"，写 `pay_period.rule_versions_json` 用。
/// 缺参数、参数值不对时和 `resolve` 报同一个错。
///
/// 表里只有库里真有的版本：缺省取参考值的两个键（`pay.holidays` 当空清单、`pay.close_change_ratio` 取参考值）和
/// 按条件可缺的 `pay.month_paid_days`，没有任何版本时不在返回的表里；版本齐全时工资、个税是 13 项。
/// 社保键存了版本的（哪怕九个没存齐）也原样带出——社保参数改动之后，编辑中的月份才会像其他参数一样
/// 亮"结果不是最新的"（二期第 2 步开发方案 1.2）。只有一处例外：旧库（v0.1.0）按三个档位存的公积金上下限，
/// 带出来的是按当月档位定下来的那一个下限（现在的写法），以后照着这份快照复算不用再找档位的记录。
pub fn resolved_versions(
    rules: &[PayRule],
    month: PayMonth,
    tax_period: TaxPeriod,
) -> Result<BTreeMap<String, (YearMonth, String)>, DomainError> {
    let mut versions: BTreeMap<String, (YearMonth, String)> =
        calculation_versions(rules, month, tax_period)?
            .into_iter()
            .map(|(key, rule)| {
                (
                    key.to_string(),
                    (rule.effective_from, rule.value_text.clone()),
                )
            })
            .collect();
    // 社保键先走一遍和 resolve 相同的校验（坏值报同一个错），再把真有的版本带出来
    crate::social::assemble(rules, month.0)?;
    for spec in RULES
        .iter()
        .filter(|spec| spec.key.starts_with(keys::SOCIAL_PREFIX))
    {
        if let Some(rule) = effective(rules, spec.key, month.0) {
            let text = if spec.key == keys::HPF_BOUNDS {
                crate::social::hpf_snapshot_text(rules, rule, month.0)?
            } else {
                rule.value_text.clone()
            };
            versions.insert(spec.key.to_string(), (rule.effective_from, text));
        }
    }
    Ok(versions)
}

// ---------- 发薪日 ----------

/// 几号发（`day`，31 表示月末）；`lag_months` 是 0 表示当月发当月，1 表示次月发上月。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PaydayRule {
    /// 几号发工资，1 到 31。
    pub day: u8,
    /// 发的是哪个月的工资：0 当月发当月，1 次月发上月。
    pub lag_months: u8,
}

/// 发薪日的两项都按工资月份取版本。都没有时是 `Ok(None)`（发薪日还没定，使用者直接填日期）；只有一条时报错——
/// 带不出日期，也不替使用者猜；都有时各自校验，装成 [`PaydayRule`]。
pub fn resolve_payday(
    rules: &[PayRule],
    month: PayMonth,
) -> Result<Option<PaydayRule>, DomainError> {
    let (day, lag) = match (
        effective(rules, keys::PAY_DAY, month.0),
        effective(rules, keys::PAY_MONTH_LAG, month.0),
    ) {
        (None, None) => return Ok(None),
        (Some(day), Some(lag)) => (day, lag),
        _ => {
            return Err(DomainError::general(format!(
                "「{LABEL_PAY_DAY}」和「{LABEL_PAY_MONTH_LAG}」要一起设置，请到工资规则里填入并核对"
            )));
        }
    };
    Ok(Some(PaydayRule {
        day: pay_day_value(known(keys::PAY_DAY)?, value_text(day))?,
        lag_months: pay_month_lag_value(known(keys::PAY_MONTH_LAG)?, value_text(lag))?,
    }))
}

/// 新建月份时带出计划发放日期；`rule` 是 `None` 时返回 `None`（界面上让使用者直接填日期）。
///
/// 发放的月份是工资月份往后推 `lag_months` 个月；日子取"几号"和那个月天数里小的那个，所以 31 在二月自然就是月末。
/// 不做"遇到周末、节假日提前或推迟"的调整——带出来之后由使用者改。
pub fn default_pay_date(rule: Option<&PaydayRule>, month: PayMonth) -> Option<Date> {
    let rule = rule?;
    let paid_in = match rule.lag_months {
        0 => Some(month),
        1 => month.next(),
        _ => None,
    }?;
    let last_day = i32::from(paid_in.last_day()?.day());
    let day = i32::from(rule.day).min(last_day);
    Date::new(paid_in.0.year, paid_in.0.month, i8::try_from(day).ok()?).ok()
}

// ---------- 结构化参数的值文本 ⇄ 行 ----------
// 值文本和行之间的编解码（总纲 3.3）：界面上的结构化编辑器和历史版本对话框只能用下面的 parse_* / format_*，
// 不自己拼 JSON——金额在 JSON 里是十进制文本，不是 JSON 数字（JSON 数字是浮点，红线 6）。parse_* 顺带做校验
// （这三个键的 validate_rule 就是调它），错的文字带着键的名称；format_* 把行写回规范的值文本，自己不校验。

/// 专项附加扣除参考标准的一行。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeductionStandard {
    /// 扣除项目的编码（字典「扣除项目」的取值编码，例如 `child_education`）。
    pub kind: String,
    /// 每月的参考标准；没有每月标准的（比如大病医疗，年度汇算时据实扣除）是 `None`。
    pub monthly_cents: Option<i64>,
    /// 说明（例如"每个子女每月"），可以空。
    pub note: String,
}

// 值文本里一行的形状。金额和日期的栏位一律是字符串：写成 JSON 数字（`"up_to":36000`）算格式不对，不替它转。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct BracketJson {
    #[serde(deserialize_with = "amount_or_null")]
    up_to: Option<String>,
    rate: String,
    quick_deduction: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct StandardJson {
    kind: String,
    #[serde(deserialize_with = "amount_or_null")]
    monthly: Option<String>,
    note: String,
}

/// 金额栏：带引号的十进制元文本，或者 `null`。
///
/// 不直接写成 `Option<String>`：它把"少写了这一项"也读成 `None`，分不出"就是没有"和"漏写"。
fn amount_or_null<'de, D>(deserializer: D) -> Result<Option<String>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    match Value::deserialize(deserializer)? {
        Value::Null => Ok(None),
        Value::String(text) => Ok(Some(text)),
        other => Err(serde::de::Error::custom(format!(
            "要写成带引号的金额文本或 null，不是 {other}"
        ))),
    }
}

/// 把值文本读成"行"：根上必须是一个数组，每一行按 `T` 的形状读——少了一项、多了不认识的键、栏位的类型不对，
/// 都算格式不对（领域分册 2.3）。
fn decode_rows<T: DeserializeOwned>(
    value: &str,
    key: &'static str,
    label: &'static str,
    unit: &str,
) -> Result<Vec<T>, DomainError> {
    let shape = |detail: String| DomainError::new(key, format!("「{label}」的格式不对：{detail}"));
    let Value::Array(items) =
        serde_json::from_str::<Value>(value).map_err(|error| shape(error.to_string()))?
    else {
        return Err(shape("要写成 JSON 数组".to_string()));
    };
    items
        .into_iter()
        .enumerate()
        .map(|(index, item)| {
            serde_json::from_value(item).map_err(|error| {
                DomainError::new(
                    key,
                    format!("「{label}」第 {} {unit}的格式不对：{error}", index + 1),
                )
            })
        })
        .collect()
}

/// 值文本里的一栏金额 → "分"。
fn json_amount(key: &'static str, label: &str, what: &str, text: &str) -> Result<i64, DomainError> {
    match money::parse_cents(text) {
        Ok(Some(cents)) => Ok(cents),
        Ok(None) | Err(_) => Err(DomainError::new(
            key,
            format!("「{label}」{what}「{text}」要写成金额，例如 36000.00"),
        )),
    }
}

/// "分"写成不带千分位的元，固定两位小数（值文本里的写法）。
fn plain_yuan(cents: i64) -> String {
    let sign = if cents < 0 { "-" } else { "" };
    let absolute = cents.unsigned_abs();
    format!("{sign}{}.{:02}", absolute / 100, absolute % 100)
}

/// 预扣率表的值文本 → 表。值文本是一个数组，每一级 `{"up_to":"36000.00","rate":"0.03","quick_deduction":"0.00"}`：
/// 至少一级；`up_to` 只有最后一级可以是 `null`，其余是金额、都大于 0、严格递增；`rate` 按 [`parse_ratio`]；
/// `quick_deduction` 是金额、不小于 0。根本不是 JSON、形状不对 → "「预扣率表」…的格式不对：…"。
pub fn parse_withholding_table(value: &str) -> Result<WithholdingTable, DomainError> {
    const KEY: &str = keys::WITHHOLDING_TABLE;
    let rows: Vec<BracketJson> = decode_rows(value, KEY, LABEL_WITHHOLDING_TABLE, "级")?;
    if rows.is_empty() {
        return Err(DomainError::new(
            KEY,
            format!(
                "「{LABEL_WITHHOLDING_TABLE}」至少一级，现在一级都没有；请添加一级，或者作废这一版"
            ),
        ));
    }
    let last_index = rows.len() - 1;
    let mut brackets: Vec<WithholdingBracket> = Vec::with_capacity(rows.len());
    for (index, row) in rows.iter().enumerate() {
        let level = index + 1;
        let is_last = index == last_index;
        let up_to_cents = match (row.up_to.as_deref(), is_last) {
            (None, true) => None,
            (None, false) => {
                return Err(DomainError::new(
                    KEY,
                    format!(
                        "「{LABEL_WITHHOLDING_TABLE}」第 {level} 级没有上限：只有最后一级可以没有上限"
                    ),
                ));
            }
            (Some(_), true) => {
                return Err(DomainError::new(
                    KEY,
                    format!(
                        "「{LABEL_WITHHOLDING_TABLE}」的最后一级不设上限，第 {level} 级的上限要留空（null）"
                    ),
                ));
            }
            (Some(text), false) => {
                let cents = json_amount(
                    KEY,
                    LABEL_WITHHOLDING_TABLE,
                    &format!("第 {level} 级的上限"),
                    text,
                )?;
                if cents <= 0 {
                    return Err(DomainError::new(
                        KEY,
                        format!("「{LABEL_WITHHOLDING_TABLE}」第 {level} 级的上限要大于 0"),
                    ));
                }
                Some(cents)
            }
        };
        if let (Some(previous), Some(this)) = (
            brackets.last().and_then(|bracket| bracket.up_to_cents),
            up_to_cents,
        ) && this <= previous
        {
            return Err(DomainError::new(
                KEY,
                format!("「{LABEL_WITHHOLDING_TABLE}」第 {level} 级上限不大于前一级"),
            ));
        }
        let rate = parse_ratio(&row.rate).map_err(|error| {
            DomainError::new(
                KEY,
                format!(
                    "「{LABEL_WITHHOLDING_TABLE}」第 {level} 级的预扣率{}",
                    error.message
                ),
            )
        })?;
        let quick_deduction_cents = json_amount(
            KEY,
            LABEL_WITHHOLDING_TABLE,
            &format!("第 {level} 级的速算扣除数"),
            &row.quick_deduction,
        )?;
        if quick_deduction_cents < 0 {
            return Err(DomainError::new(
                KEY,
                format!("「{LABEL_WITHHOLDING_TABLE}」第 {level} 级的速算扣除数不能是负数"),
            ));
        }
        brackets.push(WithholdingBracket {
            up_to_cents,
            rate,
            quick_deduction_cents,
        });
    }
    Ok(WithholdingTable { brackets })
}

/// 预扣率表的表 → 值文本：同样的形状，金额写成固定两位小数的元，预扣率写成最简的十进制文本（`0.03`、`0.1`），
/// 最后一级的 `up_to` 是 `null`。不校验，传进来的行是编辑器校验过的。
pub fn format_withholding_table(table: &WithholdingTable) -> String {
    let rows: Vec<BracketJson> = table
        .brackets
        .iter()
        .map(|bracket| BracketJson {
            up_to: bracket.up_to_cents.map(plain_yuan),
            rate: bracket.rate.normalize().to_string(),
            quick_deduction: plain_yuan(bracket.quick_deduction_cents),
        })
        .collect();
    // 行里只有字符串和 null，写成 JSON 不会失败
    serde_json::to_string(&rows).expect("预扣率表的行只有字符串和 null，序列化不会失败")
}

/// 专项附加扣除参考标准的值文本 → 各行。值文本是一个数组，每一行
/// `{"kind":"child_education","monthly":"2000.00","note":"每个子女每月"}`：至少一项；`kind` 不能空、不能重复；
/// `monthly` 是金额、不小于 0，可以是 `null`（没有每月的标准，比如大病医疗）；`note` 可以空。
pub fn parse_deduction_standards(value: &str) -> Result<Vec<DeductionStandard>, DomainError> {
    const KEY: &str = keys::DEDUCTION_STANDARDS;
    let rows: Vec<StandardJson> = decode_rows(value, KEY, LABEL_DEDUCTION_STANDARDS, "行")?;
    if rows.is_empty() {
        return Err(DomainError::new(
            KEY,
            format!(
                "「{LABEL_DEDUCTION_STANDARDS}」至少一项，现在一项都没有；请添加一项，或者作废这一版"
            ),
        ));
    }
    let mut standards: Vec<DeductionStandard> = Vec::with_capacity(rows.len());
    for (index, row) in rows.iter().enumerate() {
        let line = index + 1;
        if row.kind.trim().is_empty() {
            return Err(DomainError::new(
                KEY,
                format!("「{LABEL_DEDUCTION_STANDARDS}」第 {line} 行没有填扣除项目"),
            ));
        }
        if standards.iter().any(|standard| standard.kind == row.kind) {
            return Err(DomainError::new(
                KEY,
                format!(
                    "「{LABEL_DEDUCTION_STANDARDS}」里「{}」出现了两次",
                    row.kind
                ),
            ));
        }
        let monthly_cents = match row.monthly.as_deref() {
            None => None,
            Some(text) => {
                let cents = json_amount(
                    KEY,
                    LABEL_DEDUCTION_STANDARDS,
                    &format!("第 {line} 行的参考标准"),
                    text,
                )?;
                if cents < 0 {
                    return Err(DomainError::new(
                        KEY,
                        format!("「{LABEL_DEDUCTION_STANDARDS}」第 {line} 行的参考标准不能是负数"),
                    ));
                }
                Some(cents)
            }
        };
        standards.push(DeductionStandard {
            kind: row.kind.clone(),
            monthly_cents,
            note: row.note.clone(),
        });
    }
    Ok(standards)
}

/// 专项附加扣除参考标准的各行 → 值文本：同样的形状，`monthly` 是 `null` 或固定两位小数的元。不校验。
pub fn format_deduction_standards(standards: &[DeductionStandard]) -> String {
    let rows: Vec<StandardJson> = standards
        .iter()
        .map(|standard| StandardJson {
            kind: standard.kind.clone(),
            monthly: standard.monthly_cents.map(plain_yuan),
            note: standard.note.clone(),
        })
        .collect();
    // 行里只有字符串和 null，写成 JSON 不会失败
    serde_json::to_string(&rows).expect("扣除参考标准的行只有字符串和 null，序列化不会失败")
}

/// 法定节假日的值文本 → 日期。值文本是一个日期数组 `["2027-01-01","2027-02-06"]`：每一项必须是 `YYYY-MM-DD`
/// （`2027-2-6`、`20270206` 都不认）；顺序不限、重复可以，**解析的结果从小到大、去过重**；空数组 `[]` 合法。
pub fn parse_holidays(value: &str) -> Result<Vec<Date>, DomainError> {
    const KEY: &str = keys::HOLIDAYS;
    let texts: Vec<String> = decode_rows(value, KEY, LABEL_HOLIDAYS, "项")?;
    let mut days: Vec<Date> = Vec::with_capacity(texts.len());
    for text in &texts {
        let Some(day) = strict_day(text) else {
            return Err(DomainError::new(
                KEY,
                format!(
                    "「{LABEL_HOLIDAYS}」的「{text}」认不出是日期，请写成 2027-01-01 这样的形式"
                ),
            ));
        };
        days.push(day);
    }
    days.sort_unstable();
    days.dedup();
    Ok(days)
}

/// 只认程序自己写出的 `YYYY-MM-DD`：按宽松写法解析出来之后再写回去，要和原文一字不差——所以 `2027-2-6`、
/// `20270206` 都不算。和 `pay_model.rs` 读快照日期的办法一样（那里的函数是私有的，这里照写一份）。
fn strict_day(text: &str) -> Option<Date> {
    let day = dates::parse_day(text, "holiday").ok()?;
    (dates::format_day(day) == text).then_some(day)
}

/// 法定节假日的日期 → 值文本：`YYYY-MM-DD` 数组，从小到大、去过重。不校验。
pub fn format_holidays(days: &[Date]) -> String {
    let mut sorted = days.to_vec();
    sorted.sort_unstable();
    sorted.dedup();
    let texts: Vec<String> = sorted.iter().map(|day| dates::format_day(*day)).collect();
    // 清单里只有字符串，写成 JSON 不会失败
    serde_json::to_string(&texts).expect("法定节假日的清单只有字符串，序列化不会失败")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pay_model::PayRuleId;
    use crate::social::HpfDistrict;

    // ---------- 夹具 ----------

    fn ym(year: i16, month: i8) -> YearMonth {
        YearMonth::new(year, month).expect("测试用的年月")
    }

    fn pay(year: i16, month: i8) -> PayMonth {
        PayMonth::new(year, month).expect("测试用的工资月份")
    }

    fn tax(year: i16, month: i8) -> TaxPeriod {
        TaxPeriod::new(year, month).expect("测试用的税款所属期")
    }

    fn day(year: i16, month: i8, day: i8) -> Date {
        Date::new(year, month, day).expect("测试用的日期")
    }

    fn dec(text: &str) -> Decimal {
        Decimal::from_str_exact(text).expect("测试用的十进制数")
    }

    /// 一版参数（没作废、没有说明）。
    fn rule(id: i64, key: &str, from: YearMonth, value: &str) -> PayRule {
        PayRule {
            id: PayRuleId(id),
            rule_key: key.to_string(),
            effective_from: from,
            value_text: value.to_string(),
            note: String::new(),
            voided: false,
        }
    }

    /// 每个有参考值的键各一版，都从 `from` 起生效——12 个（发薪日两项没有参考值，法定节假日的参考值是空的）。
    fn reference_rules(from: YearMonth) -> Vec<PayRule> {
        let mut rules = Vec::new();
        for spec in RULES {
            if let Some(value) = default_value(spec.key) {
                rules.push(rule(rules.len() as i64 + 1, spec.key, from, value));
            }
        }
        rules
    }

    /// 去掉某个键的全部版本。
    fn without(rules: &[PayRule], key: &str) -> Vec<PayRule> {
        rules
            .iter()
            .filter(|rule| rule.rule_key != key)
            .cloned()
            .collect()
    }

    /// 把某个键的那一版改一个值。
    fn revalue(rules: &[PayRule], key: &str, value: &str) -> Vec<PayRule> {
        rules
            .iter()
            .map(|rule| {
                let mut rule = rule.clone();
                if rule.rule_key == key {
                    rule.value_text = value.to_string();
                }
                rule
            })
            .collect()
    }

    /// 取 2027-03 这一套（当月发放）。
    fn settle(rules: &[PayRule]) -> Result<PayRuleSet, DomainError> {
        resolve(rules, pay(2027, 3), tax(2027, 3))
    }

    fn bracket(
        up_to_cents: Option<i64>,
        rate: &str,
        quick_deduction_cents: i64,
    ) -> WithholdingBracket {
        WithholdingBracket {
            up_to_cents,
            rate: dec(rate),
            quick_deduction_cents,
        }
    }

    /// 参考的预扣率表（预扣率表一的七级）。
    fn reference_table() -> WithholdingTable {
        WithholdingTable {
            brackets: vec![
                bracket(Some(3_600_000), "0.03", 0),
                bracket(Some(14_400_000), "0.10", 252_000),
                bracket(Some(30_000_000), "0.20", 1_692_000),
                bracket(Some(42_000_000), "0.25", 3_192_000),
                bracket(Some(66_000_000), "0.30", 5_292_000),
                bracket(Some(96_000_000), "0.35", 8_592_000),
                bracket(None, "0.45", 18_192_000),
            ],
        }
    }

    fn table_text(brackets: &[WithholdingBracket]) -> String {
        format_withholding_table(&WithholdingTable {
            brackets: brackets.to_vec(),
        })
    }

    // ---------- 登记清单 ----------

    #[test]
    fn every_rule_is_registered_once() {
        assert_eq!(RULES.len(), 25);
        let mut keys: Vec<&str> = RULES.iter().map(|spec| spec.key).collect();
        keys.sort_unstable();
        keys.dedup();
        assert_eq!(keys.len(), RULES.len(), "键不重复");
        for spec in RULES {
            assert!(spec.key.contains('.'), "{}", spec.key);
            assert!(!spec.label.is_empty(), "{}", spec.key);
            assert!(!spec.description.is_empty(), "{}", spec.key);
            assert_eq!(super::spec(spec.key), Some(spec));
        }
        assert_eq!(
            RULES
                .iter()
                .filter(|spec| spec.scope == RuleScope::PayMonth)
                .count(),
            13,
            "工资规则按工资月份取值"
        );
        assert_eq!(
            RULES
                .iter()
                .filter(|spec| spec.scope == RuleScope::TaxPeriod)
                .count(),
            3,
            "个税参数按税款所属期取值"
        );
        assert_eq!(
            RULES
                .iter()
                .filter(|spec| spec.scope == RuleScope::Contribution)
                .count(),
            9,
            "社保参数按缴费月份取值（二期第 2 步开发方案 1.3；2026-12-27 起公积金下限不分档，少了档位那一键）"
        );
        assert_eq!(default_value(keys::CLOSE_CHANGE_RATIO), Some("0.10"));
        // 没有参考值的三项：发薪日两项由使用者定，法定节假日的参考值是空的
        assert_eq!(default_value(keys::PAY_DAY), None);
        assert_eq!(default_value(keys::PAY_MONTH_LAG), None);
        assert_eq!(default_value(keys::HOLIDAYS), None);
        assert_eq!(super::spec("no.such.key"), None);
        assert_eq!(default_value("no.such.key"), None);
        assert_eq!(RuleScope::PayMonth.label(), "工资月份");
        assert_eq!(RuleScope::TaxPeriod.label(), "税款所属期");
        assert_eq!(RuleScope::Contribution.label(), "缴费月份");
        // 社保键都带统一的前缀，is_for_calculation 靠它排除
        for spec in RULES
            .iter()
            .filter(|spec| spec.scope == RuleScope::Contribution)
        {
            assert!(spec.key.starts_with(keys::SOCIAL_PREFIX), "{}", spec.key);
        }
        // 选择项的编码和取值后的类型对得上
        for (code, _) in UNION_BASE_CHOICES {
            assert_eq!(
                UnionBase::from_code(code).map(UnionBase::as_str),
                Some(*code)
            );
        }
        for (code, _) in PRORATION_BASIS_CHOICES {
            assert_eq!(
                ProrationBasis::from_code(code).map(ProrationBasis::as_str),
                Some(*code)
            );
        }
        // 旧版公积金档位的三个编码和取值对得上（读旧库要靠它）
        for district in crate::social::HpfDistrict::ALL {
            assert_eq!(HpfDistrict::from_code(district.as_str()), Some(district));
        }
        assert_eq!(UnionBase::from_code("net"), None);
        assert_eq!(ProrationBasis::from_code("by_day"), None);
        assert_eq!(HpfDistrict::from_code("class4"), None);
    }

    #[test]
    fn reference_values_pass_their_own_validation() {
        for spec in RULES {
            if let Some(value) = default_value(spec.key) {
                assert_eq!(validate_rule(spec.key, value), Ok(()), "{}", spec.key);
            }
        }
    }

    // ---------- 校验 ----------

    #[test]
    fn ratios_are_non_negative_with_at_most_four_decimals() {
        assert_eq!(parse_ratio("0.40"), Ok(dec("0.40")));
        assert_eq!(parse_ratio(" 0.005 "), Ok(dec("0.005")));
        assert_eq!(parse_ratio("1"), Ok(dec("1")));
        assert_eq!(parse_ratio("0.40000"), Ok(dec("0.4")), "先规范化再数小数位");
        assert_eq!(parse_ratio("0"), Ok(dec("0")));
        for (text, needle) in [
            ("-0.1", "0 到 1"),
            ("0.12345", "最多 4 位小数"),
            ("1.0001", "0 到 1"),
            ("abc", "不是数"),
            ("", "不是数"),
            ("   ", "不是数"),
        ] {
            let error = parse_ratio(text).expect_err("不该通过");
            assert_eq!(error.field, None);
            assert!(
                error.message.contains(needle),
                "{text:?}: {}",
                error.message
            );
        }
    }

    #[test]
    fn ratios_reject_odd_notations() {
        // 科学记数法、NaN 是 Decimal::from_str_exact 本来就不认的；带正号、下划线、缺整数或小数部分的写法它认，
        // 这里挡住——存进库的值文本只有一种写法，以后显示、复算才不会出怪样子
        for text in [
            "1e-2", "1E-2", "NaN", "inf", "+0.5", "0.4_0", "1_0", ".5", "5.", "--1", "1.2.3", "-",
            "0,4", "０.４",
        ] {
            assert!(parse_ratio(text).is_err(), "{text:?} 不该认");
        }
    }

    #[test]
    fn rule_values_are_checked_by_kind() {
        let ok = |key: &str, value: &str| {
            assert_eq!(validate_rule(key, value), Ok(()), "{key} = {value:?}");
        };
        let bad = |key: &str, value: &str, needle: &str| {
            let error = validate_rule(key, value).expect_err("不该通过");
            assert_eq!(error.field, Some(key), "{key} = {value:?}");
            assert!(
                error.message.contains(needle),
                "{key} = {value:?}: {}",
                error.message
            );
            assert!(error.message.contains('「'), "文字带上键的名称");
        };
        let reference_table = WITHHOLDING_TABLE_JSON;
        let reference_standards = DEDUCTION_STANDARDS_JSON;

        // 每个键的合法值
        ok(keys::FIXED_RATIO, "0.40");
        ok(keys::FIXED_RATIO, " 0.4 ");
        ok(keys::PERFORMANCE_RATIO, "0.60");
        ok(keys::ADVANCE_RATIO, "0.30");
        ok(keys::UNION_RATIO, "0.005");
        ok(keys::UNION_BASE, "after_tax");
        ok(keys::UNION_BASE, "gross");
        ok(keys::UNION_ROUND_BASE, "ten_yuan:half_up");
        ok(keys::UNION_ROUND_FEE, "yuan:floor");
        ok(keys::UNION_ROUND_FEE, "yuan:ceil");
        ok(keys::UNION_ROUND_FEE, " cent ");
        ok(keys::PRORATION_BASIS, "paid_days");
        ok(keys::PRORATION_BASIS, "calendar_days");
        ok(keys::MONTH_PAID_DAYS, "21.75");
        ok(keys::MONTH_PAID_DAYS, "31");
        ok(keys::PAY_DAY, "15");
        ok(keys::PAY_DAY, "31");
        ok(keys::PAY_MONTH_LAG, "0");
        ok(keys::PAY_MONTH_LAG, "1");
        ok(keys::BASIC_DEDUCTION, "5000.00");
        ok(keys::BASIC_DEDUCTION, "5,000");
        ok(keys::BASIC_DEDUCTION, "0");
        ok(keys::WITHHOLDING_TABLE, reference_table);
        ok(
            keys::WITHHOLDING_TABLE,
            r#"[{"up_to":null,"rate":"0.03","quick_deduction":"0.00"}]"#,
        );
        ok(keys::DEDUCTION_STANDARDS, reference_standards);
        ok(keys::CLOSE_CHANGE_RATIO, "0.10");
        ok(keys::CLOSE_CHANGE_RATIO, "1");
        ok(keys::HOLIDAYS, "[]");
        ok(keys::HOLIDAYS, r#"["2027-01-01","2027-02-06"]"#);

        // 每个键的非法值
        bad(keys::FIXED_RATIO, "0.12345", "最多 4 位小数");
        bad(keys::FIXED_RATIO, "-1", "0 到 1");
        bad(keys::FIXED_RATIO, "1.5", "0 到 1");
        bad(keys::FIXED_RATIO, "", "不是数");
        bad(keys::UNION_RATIO, "-0.005", "0 到 1");
        bad(keys::UNION_BASE, "net", "只能是");
        bad(keys::UNION_BASE, "", "只能是");
        bad(keys::UNION_ROUND_BASE, "yuan:bankers", "取整方式");
        bad(keys::UNION_ROUND_BASE, "", "取整方式");
        bad(keys::UNION_ROUND_FEE, "到元", "取整方式");
        bad(keys::PRORATION_BASIS, "by_day", "只能是");
        bad(keys::MONTH_PAID_DAYS, "0", "大于 0、不超过 31");
        bad(keys::MONTH_PAID_DAYS, "31.5", "大于 0、不超过 31");
        bad(keys::MONTH_PAID_DAYS, "21.87654", "最多 4 位小数");
        bad(keys::MONTH_PAID_DAYS, "abc", "不是数");
        bad(keys::PAY_DAY, "0", "1 到 31");
        bad(keys::PAY_DAY, "32", "1 到 31");
        bad(keys::PAY_DAY, "abc", "1 到 31");
        bad(keys::PAY_DAY, "15.5", "1 到 31");
        bad(keys::PAY_MONTH_LAG, "2", "0 或 1");
        bad(keys::PAY_MONTH_LAG, "-1", "0 或 1");
        bad(keys::BASIC_DEDUCTION, "五千", "要写成金额");
        bad(keys::BASIC_DEDUCTION, "-1", "要写成金额");
        bad(keys::BASIC_DEDUCTION, "", "要写成金额");
        bad(keys::CLOSE_CHANGE_RATIO, "1.5", "0 到 1");
        bad(keys::CLOSE_CHANGE_RATIO, "-0.1", "0 到 1");
        bad(keys::CLOSE_CHANGE_RATIO, "0.12345", "最多 4 位小数");

        // 预扣率表
        bad(keys::WITHHOLDING_TABLE, "[]", "至少一级");
        bad(
            keys::WITHHOLDING_TABLE,
            &table_text(&[
                bracket(Some(3_600_000), "0.03", 0),
                bracket(Some(1_000), "0.45", 0),
            ]),
            "最后一级",
        );
        bad(
            keys::WITHHOLDING_TABLE,
            &table_text(&[bracket(Some(3_600_000), "0.03", 0)]),
            "最后一级",
        );
        bad(
            keys::WITHHOLDING_TABLE,
            &table_text(&[bracket(None, "0.03", 0), bracket(None, "0.45", 0)]),
            "只有最后一级可以没有上限",
        );
        bad(
            keys::WITHHOLDING_TABLE,
            &table_text(&[
                bracket(Some(14_400_000), "0.10", 0),
                bracket(Some(3_600_000), "0.03", 0),
                bracket(None, "0.45", 0),
            ]),
            "第 2 级上限不大于前一级",
        );
        bad(
            keys::WITHHOLDING_TABLE,
            &table_text(&[
                bracket(Some(3_600_000), "0.03", 0),
                bracket(Some(3_600_000), "0.10", 0),
                bracket(None, "0.45", 0),
            ]),
            "不大于前一级",
        );
        bad(
            keys::WITHHOLDING_TABLE,
            &table_text(&[bracket(Some(0), "0.03", 0), bracket(None, "0.45", 0)]),
            "上限要大于 0",
        );
        bad(
            keys::WITHHOLDING_TABLE,
            &table_text(&[bracket(Some(3_600_000), "1.2", 0), bracket(None, "0.45", 0)]),
            "0 到 1",
        );
        bad(
            keys::WITHHOLDING_TABLE,
            &table_text(&[
                bracket(Some(3_600_000), "0.03", -100),
                bracket(None, "0.45", 0),
            ]),
            "不能是负数",
        );
        bad(
            keys::WITHHOLDING_TABLE,
            r#"[{"up_to":36000,"rate":"0.03","quick_deduction":"0.00"},{"up_to":null,"rate":"0.45","quick_deduction":"0.00"}]"#,
            "格式",
        );
        bad(
            keys::WITHHOLDING_TABLE,
            r#"[{"up_to":"36000.00","rate":"0.03","quick_deduction":"0.00","note":"x"},{"up_to":null,"rate":"0.45","quick_deduction":"0.00"}]"#,
            "格式",
        );
        bad(
            keys::WITHHOLDING_TABLE,
            r#"[{"up_to":"36000.00","quick_deduction":"0.00"},{"up_to":null,"rate":"0.45","quick_deduction":"0.00"}]"#,
            "格式",
        );
        bad(
            keys::WITHHOLDING_TABLE,
            r#"[{"rate":"0.03","quick_deduction":"0.00"}]"#,
            "格式",
        );
        bad(keys::WITHHOLDING_TABLE, r#"{"up_to":null}"#, "格式");
        bad(keys::WITHHOLDING_TABLE, "坏 json", "格式");
        bad(keys::WITHHOLDING_TABLE, "", "格式");
        bad(
            keys::WITHHOLDING_TABLE,
            &table_text(&[
                bracket(Some(3_600_000), "0.03", 0),
                bracket(None, "0.45", 0),
            ])
            .replace("36000.00", "三万六"),
            "要写成金额",
        );

        // 专项附加扣除参考标准
        bad(keys::DEDUCTION_STANDARDS, "坏 json", "格式");
        bad(
            keys::DEDUCTION_STANDARDS,
            r#"[{"kind":"child_education","monthly":2000,"note":""}]"#,
            "格式",
        );
        bad(
            keys::DEDUCTION_STANDARDS,
            r#"[{"kind":"child_education","monthly":"2000.00"}]"#,
            "格式",
        );
        bad(keys::DEDUCTION_STANDARDS, "[]", "至少一项");
        bad(
            keys::DEDUCTION_STANDARDS,
            r#"[{"kind":" ","monthly":"2000.00","note":""}]"#,
            "扣除项目",
        );
        bad(
            keys::DEDUCTION_STANDARDS,
            r#"[{"kind":"child_education","monthly":"2000.00","note":""},{"kind":"child_education","monthly":"1000.00","note":""}]"#,
            "出现了两次",
        );
        bad(
            keys::DEDUCTION_STANDARDS,
            r#"[{"kind":"child_education","monthly":"-1","note":""}]"#,
            "不能是负数",
        );
        bad(
            keys::DEDUCTION_STANDARDS,
            r#"[{"kind":"child_education","monthly":"两千","note":""}]"#,
            "要写成金额",
        );

        // 法定节假日
        bad(keys::HOLIDAYS, r#"["2027-02-30"]"#, "日期");
        bad(keys::HOLIDAYS, r#"["春节"]"#, "日期");
        bad(keys::HOLIDAYS, r#"["2027-2-6"]"#, "日期");
        bad(keys::HOLIDAYS, r#"["2027-02-29"]"#, "日期");
        bad(keys::HOLIDAYS, "[20270101]", "格式");
        bad(keys::HOLIDAYS, "", "格式");
        bad(keys::HOLIDAYS, "坏 json", "格式");
        bad(keys::HOLIDAYS, r#"["2027-01-01",7]"#, "格式");

        // 键没登记过
        let error = validate_rule("no.such.key", "1").expect_err("不该通过");
        assert_eq!(error.field, None);
        assert!(error.message.contains("没有名为"), "{}", error.message);
    }

    #[test]
    fn parse_rounding_only_knows_the_seven_stored_texts() {
        for rounding in Rounding::ALL {
            assert_eq!(parse_rounding(rounding.as_str()), Ok(rounding));
            assert_eq!(
                parse_rounding(&format!("  {} ", rounding.as_str())),
                Ok(rounding)
            );
        }
        for text in ["yuan:bankers", "到元", "", "YUAN:HALF_UP"] {
            let error = parse_rounding(text).expect_err("不该通过");
            assert!(
                error.message.contains("取整方式"),
                "{text:?}: {}",
                error.message
            );
        }
        // 去掉首尾空白之后认得
        assert_eq!(
            parse_rounding(" yuan:half_up "),
            Ok(Rounding::Yuan(RoundMethod::HalfUp))
        );
    }

    // ---------- 按月份取值 ----------

    #[test]
    fn effective_takes_the_latest_version_not_after_the_month() {
        let key = keys::FIXED_RATIO;
        let first = rule(1, key, ym(2026, 1), "甲");
        let second = rule(2, key, ym(2026, 6), "乙");
        let third = rule(3, key, ym(2027, 1), "丙");
        let mut rules = vec![first.clone(), second.clone(), third.clone()];
        assert_eq!(effective(&rules, key, ym(2025, 12)), None);
        assert_eq!(effective(&rules, key, ym(2026, 3)), Some(&first));
        assert_eq!(effective(&rules, key, ym(2026, 6)), Some(&second));
        assert_eq!(effective(&rules, key, ym(2026, 12)), Some(&second));
        assert_eq!(effective(&rules, key, ym(2027, 1)), Some(&third));
        assert_eq!(effective(&rules, key, ym(2027, 12)), Some(&third));
        // 作废中间那一版：落在它管用范围里的月份，取值回到前一版
        rules[1].voided = true;
        assert_eq!(effective(&rules, key, ym(2026, 6)), Some(&first));
        assert_eq!(effective(&rules, key, ym(2026, 12)), Some(&first));
        assert_eq!(effective(&rules, key, ym(2027, 1)), Some(&third));
        // 别的键的记录不掺和；键没登记过也一样是 None
        rules.push(rule(9, keys::ADVANCE_RATIO, ym(2020, 1), "0.30"));
        assert_eq!(effective(&rules, "no.such.key", ym(2027, 12)), None);
        assert_eq!(
            effective(&rules, keys::PERFORMANCE_RATIO, ym(2027, 12)),
            None
        );
        assert_eq!(
            effective(&rules, keys::ADVANCE_RATIO, ym(2027, 12)).map(|rule| rule.id),
            Some(PayRuleId(9))
        );
    }

    #[test]
    fn effective_breaks_ties_by_larger_id() {
        let key = keys::FIXED_RATIO;
        let smaller = rule(1, key, ym(2027, 1), "甲");
        let larger = rule(2, key, ym(2027, 1), "乙");
        assert_eq!(
            effective(&[smaller.clone(), larger.clone()], key, ym(2027, 1)),
            Some(&larger)
        );
        assert_eq!(
            effective(&[larger, smaller], key, ym(2027, 1)).map(|rule| rule.id),
            Some(PayRuleId(2))
        );
        assert_eq!(
            effective(
                &[
                    rule(7, key, ym(2027, 2), "丁"),
                    rule(8, key, ym(2027, 1), "丙")
                ],
                key,
                ym(2027, 12)
            )
            .map(|rule| rule.id),
            Some(PayRuleId(7)),
            "生效月份晚的优先，不看编号"
        );
    }

    /// 二期方案 5.8 的单元测试：1 月发放的 12 月工资表用旧的工资比例和新的个税参数，2 月发放的 1 月工资表用新的。
    #[test]
    fn resolve_reads_each_rule_by_its_own_month() {
        let mut newer_table = reference_table();
        newer_table.brackets[0].rate = dec("0.05");
        let mut rules = vec![
            rule(1, keys::FIXED_RATIO, ym(2026, 1), "0.40"),
            rule(2, keys::FIXED_RATIO, ym(2027, 1), "0.45"),
            rule(3, keys::BASIC_DEDUCTION, ym(2026, 1), "5000.00"),
            rule(4, keys::BASIC_DEDUCTION, ym(2027, 1), "6000.00"),
            rule(
                5,
                keys::WITHHOLDING_TABLE,
                ym(2026, 1),
                WITHHOLDING_TABLE_JSON,
            ),
            rule(
                6,
                keys::WITHHOLDING_TABLE,
                ym(2027, 1),
                &format_withholding_table(&newer_table),
            ),
        ];
        for spec in RULES {
            let already = [
                keys::FIXED_RATIO,
                keys::BASIC_DEDUCTION,
                keys::WITHHOLDING_TABLE,
                keys::HOLIDAYS,
            ];
            if is_for_calculation(spec.key) && !already.contains(&spec.key) {
                rules.push(rule(
                    rules.len() as i64 + 1,
                    spec.key,
                    ym(2026, 1),
                    spec.default,
                ));
            }
        }

        // 1 月发放的 12 月工资表：工资月份 2026-12、税款所属期 2027-01
        let january = resolve(&rules, pay(2026, 12), tax(2027, 1)).expect("参数齐全");
        assert_eq!(
            january.fixed_ratio,
            dec("0.40"),
            "工资规则按工资月份取，还是旧比例"
        );
        assert_eq!(
            january.tax.basic_deduction_cents, 600_000,
            "个税参数按税款所属期取，已经是新年"
        );
        assert_eq!(january.tax.table.brackets[0].rate, dec("0.05"));
        // 2 月发放的 1 月工资表：工资月份 2027-01、税款所属期 2027-02
        let february = resolve(&rules, pay(2027, 1), tax(2027, 2)).expect("参数齐全");
        assert_eq!(february.fixed_ratio, dec("0.45"));
        assert_eq!(february.tax.basic_deduction_cents, 600_000);
        assert_eq!(february.tax.table.brackets[0].rate, dec("0.05"));
        // 当月发放：两边都是 2026-12，全按旧的
        let same_month = resolve(&rules, pay(2026, 12), tax(2026, 12)).expect("参数齐全");
        assert_eq!(same_month.fixed_ratio, dec("0.40"));
        assert_eq!(same_month.tax.basic_deduction_cents, 500_000);
        assert_eq!(same_month.tax.table.brackets[0].rate, dec("0.03"));
        // 其余字段都取到了参考值
        assert_eq!(
            same_month,
            PayRuleSet {
                fixed_ratio: dec("0.40"),
                performance_ratio: dec("0.60"),
                advance_ratio: dec("0.30"),
                union_fee: UnionRule {
                    ratio: dec("0.005"),
                    base: UnionBase::AfterTax,
                    round_base: Rounding::TenYuan(RoundMethod::HalfUp),
                    round_fee: Rounding::Yuan(RoundMethod::HalfUp),
                },
                proration: ProrationRule {
                    basis: ProrationBasis::PaidDays,
                    month_paid_days: dec("21.75"),
                },
                holidays: vec![],
                tax: TaxParams {
                    basic_deduction_cents: 500_000,
                    table: reference_table(),
                },
                close_change_ratio: dec("0.10"),
                social: None,
            }
        );
    }

    #[test]
    fn resolve_reports_the_first_missing_rule() {
        let error = settle(&[]).expect_err("一个参数都没有");
        assert_eq!(error.field, Some(keys::FIXED_RATIO));
        assert!(
            error.message.contains("还没有设置「固定工资比例」"),
            "{}",
            error.message
        );
        assert!(error.message.contains("工资规则"), "{}", error.message);

        let rules = without(&reference_rules(ym(2027, 1)), keys::WITHHOLDING_TABLE);
        let error = settle(&rules).expect_err("缺预扣率表");
        assert_eq!(error.field, Some(keys::WITHHOLDING_TABLE));
        assert!(
            error.message.contains("还没有设置「预扣率表（工资薪金）」"),
            "{}",
            error.message
        );

        // 同时缺几项只报 RULES 顺序里的第一项
        let rules = without(
            &without(&reference_rules(ym(2027, 1)), keys::BASIC_DEDUCTION),
            keys::PERFORMANCE_RATIO,
        );
        let error = settle(&rules).expect_err("缺两项");
        assert_eq!(error.field, Some(keys::PERFORMANCE_RATIO));

        // 某个必需的键仅有的一版被作废了，和没有一样
        let mut rules = reference_rules(ym(2027, 1));
        rules
            .iter_mut()
            .find(|rule| rule.rule_key == keys::UNION_RATIO)
            .expect("有工会经费比例")
            .voided = true;
        let error = settle(&rules).expect_err("仅有的一版作废了");
        assert_eq!(error.field, Some(keys::UNION_RATIO));
        assert!(
            error.message.contains("还没有设置「工会经费比例」"),
            "{}",
            error.message
        );
    }

    #[test]
    fn resolve_rejects_a_stored_value_that_is_wrong() {
        let rules = revalue(&reference_rules(ym(2027, 1)), keys::FIXED_RATIO, "0.12345");
        let error = settle(&rules).expect_err("存的值不对");
        assert_eq!(error.field, Some(keys::FIXED_RATIO));
        assert!(error.message.contains("固定工资比例"), "{}", error.message);
        assert!(error.message.contains("最多 4 位小数"), "{}", error.message);
        assert!(
            error.message.contains("0.12345"),
            "文字里带上存的值：{}",
            error.message
        );
        // 改对了就过
        let rules = revalue(&rules, keys::FIXED_RATIO, "0.40");
        assert!(settle(&rules).is_ok());
    }

    #[test]
    fn resolve_takes_holidays_from_the_latest_version_and_sorts_them() {
        let mut rules = reference_rules(ym(2027, 1));
        rules.push(rule(
            90,
            keys::HOLIDAYS,
            ym(2026, 1),
            r#"["2027-05-01","2027-01-01"]"#,
        ));
        rules.push(rule(91, keys::HOLIDAYS, ym(2027, 6), r#"["2027-10-01"]"#));
        let may = resolve(&rules, pay(2027, 5), tax(2027, 5)).expect("参数齐全");
        assert_eq!(
            may.holidays,
            vec![day(2027, 1, 1), day(2027, 5, 1)],
            "从小到大"
        );
        let july = resolve(&rules, pay(2027, 7), tax(2027, 7)).expect("参数齐全");
        assert_eq!(july.holidays, vec![day(2027, 10, 1)]);
        // 法定节假日按工资月份取，不按税款所属期：5 月的工资表 6 月发，用的还是 6 月之前的那一版
        let june = resolve(&rules, pay(2027, 5), tax(2027, 6)).expect("参数齐全");
        assert_eq!(june.holidays, vec![day(2027, 1, 1), day(2027, 5, 1)]);
    }

    #[test]
    fn resolve_allows_no_holidays() {
        let set = settle(&reference_rules(ym(2027, 1))).expect("没有节假日也要能算");
        assert!(set.holidays.is_empty());
        // 存了一版空的清单也一样
        let mut rules = reference_rules(ym(2027, 1));
        rules.push(rule(90, keys::HOLIDAYS, ym(2027, 1), "[]"));
        assert!(settle(&rules).expect("空清单合法").holidays.is_empty());
        // 清单本身坏了照样报错
        rules.last_mut().expect("有法定节假日").value_text = r#"["春节"]"#.to_string();
        let error = settle(&rules).expect_err("清单坏了");
        assert_eq!(error.field, Some(keys::HOLIDAYS));
        assert!(error.message.contains("日期"), "{}", error.message);
    }

    #[test]
    fn resolve_allows_a_missing_close_change_ratio() {
        let with = settle(&reference_rules(ym(2027, 1))).expect("参数齐全");
        let rules = without(&reference_rules(ym(2027, 1)), keys::CLOSE_CHANGE_RATIO);
        let without = settle(&rules).expect("没有这一项也要能算工资");
        assert_eq!(without.close_change_ratio, dec("0.10"), "取参考值");
        // 其余字段和没去掉时一样
        assert_eq!(
            PayRuleSet {
                close_change_ratio: with.close_change_ratio,
                ..without.clone()
            },
            with
        );
        let versions = resolved_versions(&rules, pay(2027, 3), tax(2027, 3)).expect("同上");
        assert_eq!(
            versions.len(),
            20,
            "表里只有库里真有的版本（12 个工资个税键 + 社保键存了参考值的 9 个，少 1）"
        );
        assert!(!versions.contains_key(keys::CLOSE_CHANGE_RATIO));
        // 有版本时按版本走，不取参考值
        let rules = revalue(
            &reference_rules(ym(2027, 1)),
            keys::CLOSE_CHANGE_RATIO,
            "0.25",
        );
        assert_eq!(
            settle(&rules).expect("参数齐全").close_change_ratio,
            dec("0.25")
        );
        assert_eq!(
            resolved_versions(&rules, pay(2027, 3), tax(2027, 3))
                .expect("同上")
                .len(),
            21
        );
    }

    #[test]
    fn resolve_skips_month_paid_days_under_calendar_days() {
        let rules = without(&reference_rules(ym(2027, 1)), keys::MONTH_PAID_DAYS);
        let by_calendar = revalue(&rules, keys::PRORATION_BASIS, ProrationBasis::CALENDAR_DAYS);
        let set = settle(&by_calendar).expect("按日历天数折算不需要月计薪天数");
        assert_eq!(set.proration.basis, ProrationBasis::CalendarDays);
        assert_eq!(set.proration.month_paid_days, dec("0"), "不会被读");
        let versions = resolved_versions(&by_calendar, pay(2027, 3), tax(2027, 3)).expect("同上");
        assert!(!versions.contains_key(keys::MONTH_PAID_DAYS));
        assert_eq!(versions.len(), 20, "12 个工资个税键少 1，加社保的 9 个");

        let by_paid_days = revalue(&rules, keys::PRORATION_BASIS, ProrationBasis::PAID_DAYS);
        let error = settle(&by_paid_days).expect_err("按计薪天数折算必须有月计薪天数");
        assert_eq!(error.field, Some(keys::MONTH_PAID_DAYS));
        assert!(
            error.message.contains("还没有设置「月计薪天数」"),
            "{}",
            error.message
        );
        let error = resolved_versions(&by_paid_days, pay(2027, 3), tax(2027, 3)).expect_err("同上");
        assert_eq!(error.field, Some(keys::MONTH_PAID_DAYS));
    }

    #[test]
    fn resolved_versions_lists_the_versions_resolve_uses() {
        let rules = reference_rules(ym(2027, 1));
        let versions = resolved_versions(&rules, pay(2027, 3), tax(2027, 3)).expect("参数齐全");
        assert_eq!(
            versions.len(),
            21,
            "没有法定节假日，工资个税 12 个键各一版，社保的 9 个键也存了参考值"
        );
        for (key, (effective_from, value_text)) in &versions {
            assert_eq!(*effective_from, ym(2027, 1), "{key}");
            assert_eq!(Some(value_text.as_str()), default_value(key), "{key}");
        }
        assert!(!versions.contains_key(keys::HOLIDAYS));
        assert!(!versions.contains_key(keys::PAY_DAY));
        assert!(!versions.contains_key(keys::DEDUCTION_STANDARDS));

        // 换了版本就跟上：各键从 2026-01 起都有一版，固定工资比例另有一版 2027-01 起的
        let mut rules = reference_rules(ym(2026, 1));
        rules.push(rule(90, keys::FIXED_RATIO, ym(2027, 1), "0.45"));
        let december = resolved_versions(&rules, pay(2026, 12), tax(2027, 1)).expect("参数齐全");
        assert_eq!(
            december[keys::FIXED_RATIO],
            (ym(2026, 1), "0.40".to_string())
        );
        let january = resolved_versions(&rules, pay(2027, 1), tax(2027, 2)).expect("参数齐全");
        assert_eq!(
            january[keys::FIXED_RATIO],
            (ym(2027, 1), "0.45".to_string())
        );
        assert_eq!(
            january[keys::PERFORMANCE_RATIO],
            (ym(2026, 1), "0.60".to_string())
        );
        assert_eq!(january.len(), 21, "社保键存了参考值，也各占一版");

        // 值文本原样带出，不去空白、不改写法
        let rules = revalue(&reference_rules(ym(2027, 1)), keys::FIXED_RATIO, " 0.4500 ");
        let versions = resolved_versions(&rules, pay(2027, 3), tax(2027, 3)).expect("参数齐全");
        assert_eq!(versions[keys::FIXED_RATIO].1, " 0.4500 ");

        // 缺了和 resolve 报同一个错
        let rules = without(&reference_rules(ym(2027, 1)), keys::UNION_RATIO);
        let expected =
            Err(resolve(&rules, pay(2027, 3), tax(2027, 3)).expect_err("缺工会经费比例"));
        assert_eq!(
            resolved_versions(&rules, pay(2027, 3), tax(2027, 3)),
            expected
        );
    }

    /// 校验和取值认的是同一份文本。值文本带首尾空白时（输入框里多打了空格，存库存的是原文），
    /// validate_rule 通过的，resolve、resolved_versions 也都要通过——不能"校验说没问题、算工资却报错"。
    #[test]
    fn padded_values_validate_resolve_and_list_versions_alike() {
        let rules: Vec<PayRule> = reference_rules(ym(2027, 1))
            .into_iter()
            .map(|mut rule| {
                rule.value_text = format!("  {} \t", rule.value_text);
                rule
            })
            .chain([rule(
                90,
                keys::HOLIDAYS,
                ym(2027, 1),
                r#"  ["2027-01-01"]  "#,
            )])
            .collect();
        for rule in &rules {
            assert_eq!(
                validate_rule(&rule.rule_key, &rule.value_text),
                Ok(()),
                "{}",
                rule.rule_key
            );
        }
        // 取到的值和不带空白时一样
        let padded = settle(&rules).expect("带空白的值文本照样取得到值");
        let plain = settle(&reference_rules(ym(2027, 1))).expect("参数齐全");
        assert_eq!(padded.holidays, vec![day(2027, 1, 1)]);
        assert_eq!(
            PayRuleSet {
                holidays: Vec::new(),
                ..padded
            },
            PayRuleSet {
                holidays: Vec::new(),
                ..plain
            }
        );
        // 值文本原样带出，不去空白
        let versions = resolved_versions(&rules, pay(2027, 3), tax(2027, 3)).expect("同上");
        assert_eq!(versions.len(), 22, "工资个税 13 个键各一版，加社保的 9 个");
        assert!(
            !versions.contains_key(keys::DEDUCTION_STANDARDS),
            "参考标准不参与计算"
        );
        for (key, (_, value_text)) in &versions {
            let rule = rules
                .iter()
                .find(|rule| rule.rule_key == *key)
                .expect("取到的版本来自这些记录");
            assert_eq!(value_text, &rule.value_text, "{key} 原样带出");
        }
        // 按日历天数折算、没有月计薪天数：带空白的折算方式也认得出是哪一种，resolve 和 resolved_versions 一致
        let rules = without(&rules, keys::MONTH_PAID_DAYS);
        let rules = revalue(&rules, keys::PRORATION_BASIS, " calendar_days ");
        let set = settle(&rules).expect("按日历天数折算不需要月计薪天数");
        assert_eq!(set.proration.basis, ProrationBasis::CalendarDays);
        assert_eq!(
            resolved_versions(&rules, pay(2027, 3), tax(2027, 3))
                .expect("同上")
                .len(),
            21,
            "12 个工资个税键少 1，加社保的 9 个"
        );
        // 按计薪天数折算、没有月计薪天数：两边报同一个错
        let rules = revalue(&rules, keys::PRORATION_BASIS, " paid_days ");
        let expected = Err(settle(&rules).expect_err("按计薪天数折算必须有月计薪天数"));
        assert_eq!(
            resolved_versions(&rules, pay(2027, 3), tax(2027, 3)),
            expected
        );
        // 发薪日两项带空白也一样
        let payday = vec![
            rule(1, keys::PAY_DAY, ym(2027, 1), " 15 "),
            rule(2, keys::PAY_MONTH_LAG, ym(2027, 1), " 1 "),
        ];
        for rule in &payday {
            assert_eq!(
                validate_rule(&rule.rule_key, &rule.value_text),
                Ok(()),
                "{}",
                rule.rule_key
            );
        }
        assert_eq!(
            resolve_payday(&payday, pay(2027, 3)),
            Ok(Some(PaydayRule {
                day: 15,
                lag_months: 1
            }))
        );
    }

    /// 评审举的三个场景逐个确认：值文本带首尾空白时，validate_rule、resolve、resolved_versions 的结论一致。
    #[test]
    fn padded_choice_and_day_count_values_do_not_split_validate_from_resolve() {
        let cases = [
            (keys::UNION_BASE, " after_tax "),
            (keys::PRORATION_BASIS, " calendar_days "),
            (keys::MONTH_PAID_DAYS, " 21.75 "),
        ];
        for (key, value) in cases {
            assert_eq!(validate_rule(key, value), Ok(()), "{key} 校验通过");
            let rules = revalue(&reference_rules(ym(2027, 1)), key, value);
            // 按日历天数折算时月计薪天数可以没有——评审的第二个场景
            let without_days = key == keys::PRORATION_BASIS;
            let rules = if without_days {
                without(&rules, keys::MONTH_PAID_DAYS)
            } else {
                rules
            };
            let set = settle(&rules)
                .unwrap_or_else(|error| panic!("{key} = {value:?}：取值也要通过，却是 {error:?}"));
            match key {
                keys::UNION_BASE => assert_eq!(set.union_fee.base, UnionBase::AfterTax),
                keys::PRORATION_BASIS => {
                    assert_eq!(set.proration.basis, ProrationBasis::CalendarDays);
                    assert_eq!(set.proration.month_paid_days, Decimal::ZERO);
                }
                keys::MONTH_PAID_DAYS => assert_eq!(set.proration.month_paid_days, dec("21.75")),
                _ => panic!("上面只列了这三个键"),
            }
            let versions = resolved_versions(&rules, pay(2027, 3), tax(2027, 3))
                .unwrap_or_else(|error| panic!("{key}：要和 resolve 的结论一致，却是 {error:?}"));
            assert_eq!(
                versions.len(),
                if without_days { 20 } else { 21 },
                "{key}：工资个税键加社保的 10 个"
            );
            assert_eq!(versions[key].1, value, "{key} 原样带出，不去空白");
        }
    }

    /// 解析函数这一层自己就容忍首尾空白——不靠调用方记得先去空白。校验和取值用的都是这些函数，
    /// 它们对带空白的值的结论一致，才不会出现"校验通过、算工资却报错"。
    #[test]
    fn leaf_parsers_tolerate_surrounding_whitespace() {
        for (key, value) in [
            (keys::UNION_BASE, " after_tax "),
            (keys::UNION_BASE, "\tgross\n"),
            (keys::PRORATION_BASIS, " calendar_days "),
            (keys::MONTH_PAID_DAYS, " 21.75 "),
            (keys::PAY_DAY, " 15 "),
            (keys::PAY_MONTH_LAG, " 1 "),
        ] {
            let spec = known(key).expect("登记过的键");
            assert_eq!(
                validate_rule(key, value),
                Ok(()),
                "{key} = {value:?} 校验通过"
            );
            match spec.kind {
                RuleKind::Choice(options) => {
                    let code = choice_value(spec, options, value).expect("选择项认得出");
                    assert_eq!(code, value.trim(), "{key}");
                }
                RuleKind::Number if key == keys::MONTH_PAID_DAYS => assert_eq!(
                    month_paid_days_value(spec, value),
                    Ok(dec("21.75")),
                    "{key}"
                ),
                RuleKind::Number if key == keys::PAY_DAY => {
                    assert_eq!(pay_day_value(spec, value), Ok(15), "{key}")
                }
                RuleKind::Number if key == keys::PAY_MONTH_LAG => {
                    assert_eq!(pay_month_lag_value(spec, value), Ok(1), "{key}")
                }
                _ => unreachable!("上面列的都是选择项或数值"),
            }
        }
        assert_eq!(decimal_text(" 21.75 "), Some(dec("21.75")));
        assert_eq!(decimal_text("\t-0.5\n"), Some(dec("-0.5")));
        assert_eq!(decimal_text(" 2 1 "), None, "中间的空格不算");
    }

    // ---------- 发薪日 ----------

    #[test]
    fn payday_needs_both_settings() {
        let both = vec![
            rule(1, keys::PAY_DAY, ym(2027, 1), "15"),
            rule(2, keys::PAY_MONTH_LAG, ym(2027, 1), "1"),
        ];
        assert_eq!(resolve_payday(&[], pay(2027, 3)), Ok(None));
        // 两条都还没生效的月份，也等于没设置
        assert_eq!(resolve_payday(&both, pay(2026, 12)), Ok(None));
        for only_one in [vec![both[0].clone()], vec![both[1].clone()]] {
            let error = resolve_payday(&only_one, pay(2027, 3)).expect_err("只设了一条");
            assert!(error.message.contains("要一起设置"), "{}", error.message);
            assert!(error.message.contains("工资规则"), "{}", error.message);
        }
        assert_eq!(
            resolve_payday(&both, pay(2027, 3)),
            Ok(Some(PaydayRule {
                day: 15,
                lag_months: 1
            }))
        );
        let bad_day = vec![rule(1, keys::PAY_DAY, ym(2027, 1), "0"), both[1].clone()];
        let error = resolve_payday(&bad_day, pay(2027, 3)).expect_err("几号不对");
        assert_eq!(error.field, Some(keys::PAY_DAY));
        assert!(error.message.contains("1 到 31"), "{}", error.message);
        let bad_lag = vec![
            both[0].clone(),
            rule(2, keys::PAY_MONTH_LAG, ym(2027, 1), "2"),
        ];
        let error = resolve_payday(&bad_lag, pay(2027, 3)).expect_err("滞后月数不对");
        assert_eq!(error.field, Some(keys::PAY_MONTH_LAG));
        assert!(error.message.contains("0 或 1"), "{}", error.message);
        // 作废的那一版不算
        let mut voided = both.clone();
        voided[1].voided = true;
        assert!(resolve_payday(&voided, pay(2027, 3)).is_err());
    }

    #[test]
    fn default_pay_date_handles_month_ends_and_year_ends() {
        let payday = |day: u8, lag_months: u8| Some(PaydayRule { day, lag_months });
        assert_eq!(
            default_pay_date(payday(31, 0).as_ref(), pay(2027, 1)),
            Some(day(2027, 1, 31))
        );
        assert_eq!(
            default_pay_date(payday(31, 0).as_ref(), pay(2027, 2)),
            Some(day(2027, 2, 28)),
            "31 在二月就是月末"
        );
        assert_eq!(
            default_pay_date(payday(31, 0).as_ref(), pay(2028, 2)),
            Some(day(2028, 2, 29)),
            "闰年"
        );
        assert_eq!(
            default_pay_date(payday(30, 0).as_ref(), pay(2027, 2)),
            Some(day(2027, 2, 28))
        );
        assert_eq!(
            default_pay_date(payday(30, 0).as_ref(), pay(2027, 4)),
            Some(day(2027, 4, 30))
        );
        assert_eq!(
            default_pay_date(payday(15, 1).as_ref(), pay(2026, 12)),
            Some(day(2027, 1, 15)),
            "跨年：12 月工资次年 1 月发"
        );
        assert_eq!(
            default_pay_date(payday(31, 1).as_ref(), pay(2027, 1)),
            Some(day(2027, 2, 28))
        );
        assert_eq!(
            default_pay_date(payday(10, 0).as_ref(), pay(2027, 6)),
            Some(day(2027, 6, 10))
        );
        assert_eq!(default_pay_date(None, pay(2027, 6)), None, "没有设置发薪日");
        // 年份到头：没有下一个月
        assert_eq!(
            default_pay_date(payday(15, 1).as_ref(), pay(i16::MAX, 12)),
            None
        );
        // 从工资规则里取出来再带出日期
        let rules = vec![
            rule(1, keys::PAY_DAY, ym(2026, 1), "15"),
            rule(2, keys::PAY_MONTH_LAG, ym(2026, 1), "1"),
        ];
        let payday_rule = resolve_payday(&rules, pay(2026, 12))
            .expect("两条都有")
            .expect("有发薪日");
        assert_eq!(
            payday_rule,
            PaydayRule {
                day: 15,
                lag_months: 1
            }
        );
        assert_eq!(
            default_pay_date(Some(&payday_rule), pay(2026, 12)),
            Some(day(2027, 1, 15))
        );
    }

    // ---------- 结构化参数的编解码 ----------

    #[test]
    fn withholding_table_round_trips_through_its_text() {
        let parsed = parse_withholding_table(WITHHOLDING_TABLE_JSON).expect("参考值合法");
        assert_eq!(parsed, reference_table());
        let text = format_withholding_table(&reference_table());
        assert_eq!(text, WITHHOLDING_TABLE_JSON, "参考值就是规范写法");
        assert_eq!(parse_withholding_table(&text), Ok(reference_table()));
        for needle in [
            r#""up_to":"36000.00""#,
            r#""rate":"0.03""#,
            r#""quick_deduction":"0.00""#,
        ] {
            assert!(text.contains(needle), "缺 {needle}");
        }
        assert!(
            text.ends_with(r#"{"up_to":null,"rate":"0.45","quick_deduction":"181920.00"}]"#),
            "最后一级没有上限：{text}"
        );
        // 没有千分位逗号：每个逗号后面只能是下一项的开头
        assert!(
            text.split(',')
                .skip(1)
                .all(|rest| rest.starts_with('"') || rest.starts_with('{')),
            "{text}"
        );
        // 字面可以不同，意思一样：0.10 写回是 0.1
        let spelled_out = text
            .replace(r#""rate":"0.1""#, r#""rate":"0.10""#)
            .replace(r#""up_to":"36000.00""#, r#""up_to":"36,000.00""#);
        assert_ne!(spelled_out, text);
        assert_eq!(
            format_withholding_table(&parse_withholding_table(&spelled_out).expect("意思一样")),
            text
        );
        // 一级的表也合法
        let single = table_text(&[bracket(None, "0.03", 0)]);
        assert_eq!(
            single,
            r#"[{"up_to":null,"rate":"0.03","quick_deduction":"0.00"}]"#
        );
        assert_eq!(
            parse_withholding_table(&single),
            Ok(WithholdingTable {
                brackets: vec![bracket(None, "0.03", 0)]
            })
        );
    }

    #[test]
    fn deduction_standards_round_trip_through_their_text() {
        let parsed = parse_deduction_standards(DEDUCTION_STANDARDS_JSON).expect("参考值合法");
        assert_eq!(parsed[0].kind, "child_education");
        assert_eq!(parsed[0].monthly_cents, Some(200_000));
        let serious_illness = parsed
            .iter()
            .find(|standard| standard.kind == "serious_illness")
            .expect("有大病医疗那一行");
        assert_eq!(
            serious_illness.monthly_cents, None,
            "大病医疗没有每月的标准"
        );
        assert_eq!(parsed.len(), 7);
        let text = format_deduction_standards(&parsed);
        assert_eq!(text, DEDUCTION_STANDARDS_JSON, "参考值就是规范写法");
        assert_eq!(parse_deduction_standards(&text), Ok(parsed.clone()));
        // 说明里的引号要转义，往返不坏
        let rows = vec![
            DeductionStandard {
                kind: "housing_rent".to_string(),
                monthly_cents: Some(110_000),
                note: r#"写成 "1500/1100/800" 三档"#.to_string(),
            },
            DeductionStandard {
                kind: "other".to_string(),
                monthly_cents: None,
                note: String::new(),
            },
        ];
        let text = format_deduction_standards(&rows);
        assert_eq!(parse_deduction_standards(&text), Ok(rows));
        assert!(text.contains(r#"\"1500/1100/800\""#), "{text}");
        // 格式不对的几种
        for (value, needle) in [
            ("坏 json", "格式"),
            (
                r#"[{"kind":"child_education","monthly":2000,"note":""}]"#,
                "格式",
            ),
            (
                r#"[{"kind":"child_education","monthly":"2000.00"}]"#,
                "格式",
            ),
            (
                r#"[{"kind":"child_education","monthly":"2000.00","note":"","extra":1}]"#,
                "格式",
            ),
            (r#"[{"monthly":"2000.00","note":""}]"#, "格式"),
            (r#"{"kind":"child_education"}"#, "格式"),
            ("[]", "至少一项"),
            (
                r#"[{"kind":" ","monthly":"2000.00","note":""}]"#,
                "扣除项目",
            ),
            (
                r#"[{"kind":"child_education","monthly":"2000.00","note":""},{"kind":"child_education","monthly":"1000.00","note":""}]"#,
                "出现了两次",
            ),
            (
                r#"[{"kind":"child_education","monthly":"-1","note":""}]"#,
                "不能是负数",
            ),
            (
                r#"[{"kind":"child_education","monthly":"两千","note":""}]"#,
                "要写成金额",
            ),
        ] {
            let error = parse_deduction_standards(value).expect_err("不该通过");
            assert_eq!(error.field, Some(keys::DEDUCTION_STANDARDS), "{value}");
            assert!(error.message.contains(needle), "{value}: {}", error.message);
        }
    }

    #[test]
    fn holidays_are_parsed_sorted_deduplicated_and_formatted() {
        assert_eq!(
            parse_holidays(r#"["2027-02-06","2027-01-01","2027-01-01"]"#),
            Ok(vec![day(2027, 1, 1), day(2027, 2, 6)])
        );
        assert_eq!(
            format_holidays(&[day(2027, 2, 6), day(2027, 1, 1)]),
            r#"["2027-01-01","2027-02-06"]"#
        );
        assert_eq!(format_holidays(&[]), "[]");
        let days = vec![day(2027, 10, 1), day(2027, 1, 1)];
        assert_eq!(
            parse_holidays(&format_holidays(&days)),
            Ok(vec![day(2027, 1, 1), day(2027, 10, 1)]),
            "写回去的值文本是从小到大、去过重的清单"
        );
        for (value, needle) in [
            (r#"["2027-02-30"]"#, "日期"),
            (r#"["春节"]"#, "日期"),
            (r#"["2027-2-6"]"#, "日期"),
            (r#"["20270206"]"#, "日期"),
            (r#"["2027/02/06"]"#, "日期"),
            (r#"["2027-01-01",20270206]"#, "格式"),
            ("[20270101]", "格式"),
            ("", "格式"),
            ("坏 json", "格式"),
            (r#"{"days":["2027-01-01"]}"#, "格式"),
        ] {
            let error = parse_holidays(value).expect_err("不该通过");
            assert_eq!(error.field, Some(keys::HOLIDAYS), "{value}");
            assert!(error.message.contains(needle), "{value}: {}", error.message);
        }
        // 错误文字点出认不出的那一项
        let error = parse_holidays(r#"["2027-01-01","2027-02-30"]"#).expect_err("不该通过");
        assert!(error.message.contains("2027-02-30"), "{}", error.message);
    }

    // ---------- 社保参数（二期第 2 步开发方案 1.2、1.3） ----------

    /// 九个社保键各存一版参考值，从 `from` 起生效。
    fn social_rules(from: YearMonth) -> Vec<PayRule> {
        let mut rules = Vec::new();
        for spec in RULES
            .iter()
            .filter(|spec| spec.scope == RuleScope::Contribution)
        {
            if let Some(value) = default_value(spec.key) {
                rules.push(rule(rules.len() as i64 + 1, spec.key, from, value));
            }
        }
        rules
    }

    /// 去掉全部社保键的版本（"没启用自动计算"的库长这样：参数一个都没存）。
    fn without_social(rules: &[PayRule]) -> Vec<PayRule> {
        rules
            .iter()
            .filter(|rule| !rule.rule_key.starts_with(keys::SOCIAL_PREFIX))
            .cloned()
            .collect()
    }

    /// 社保键不是"缺了就报错"的清单成员：一个版本都没有时 resolve 照样成功，`social` 是 `None`
    /// （第 4.5 步把人列进"算不出来"，不炸整月）；`resolved_versions` 里也不出现社保键。
    #[test]
    fn social_keys_are_not_required_and_default_to_none() {
        let wage_only = without_social(&reference_rules(ym(2027, 1)));
        let set = settle(&wage_only).expect("社保一个版本都没有不算缺参数");
        assert_eq!(set.social, None);
        let versions = resolved_versions(&wage_only, pay(2027, 3), tax(2027, 3)).expect("同上");
        assert!(
            !versions
                .keys()
                .any(|key| key.starts_with(keys::SOCIAL_PREFIX)),
            "没存的社保键不进版本表：{:?}",
            versions.keys().collect::<Vec<_>>()
        );
        // 存齐了就是 Some，参数装得出来
        let set = settle(&reference_rules(ym(2027, 1))).expect("存齐社保参考值");
        let social = set.social.expect("社保参数装出来了");
        assert_eq!(social.hpf_bounds.lower_cents, 227_000);
        // 存了版本的社保键进版本表，社保参数改动后编辑中月份才会亮"结果不是最新的"
        let versions = resolved_versions(&reference_rules(ym(2027, 1)), pay(2027, 3), tax(2027, 3))
            .expect("同上");
        assert_eq!(
            versions[keys::RATE_PENSION],
            (
                ym(2027, 1),
                r#"{"unit":"0.16","person":"0.08"}"#.to_string()
            )
        );
        // 存了一半也是 None（不拿半套参数猜着算），已有的那一版照样进版本表
        let mut partial = wage_only;
        partial.push(rule(
            90,
            keys::RATE_PENSION,
            ym(2027, 1),
            r#"{"unit":"0.16","person":"0.08"}"#,
        ));
        assert_eq!(settle(&partial).expect("存一半也不炸整月").social, None);
        let versions = resolved_versions(&partial, pay(2027, 3), tax(2027, 3)).expect("同上");
        assert!(
            versions.contains_key(keys::RATE_PENSION),
            "存了的那一版进版本表"
        );
        assert!(!versions.contains_key(keys::BASE_BOUNDS), "没存的不进");
    }

    /// 旧库（v0.1.0）的公积金上下限按三个档位存：写进封账快照的是按那个月的档位定下来的那一个下限
    /// （现在的写法），档位记录本身不进快照；没有档位记录、定不下来的原样带出。
    #[test]
    fn legacy_hpf_tiers_are_snapshotted_in_the_current_shape() {
        let legacy = r#"{"upper":"32543.00","lower":"2270.00","lower_class2":"2120.00","lower_class3":"1970.00"}"#;
        let mut rules = reference_rules(ym(2026, 1));
        for version in rules
            .iter_mut()
            .filter(|version| version.rule_key == keys::HPF_BOUNDS)
        {
            version.value_text = legacy.to_string();
        }
        rules.push(rule(95, keys::HPF_DISTRICT, ym(2026, 1), "class1"));
        rules.push(rule(96, keys::HPF_DISTRICT, ym(2026, 6), "class2"));
        let versions = resolved_versions(&rules, pay(2026, 3), tax(2026, 4)).expect("参数齐全");
        assert_eq!(
            versions[keys::HPF_BOUNDS],
            (
                ym(2026, 1),
                r#"{"upper":"32543.00","lower":"2270.00"}"#.to_string()
            ),
            "3 月用一类区的下限，写成现在的样子"
        );
        assert!(
            !versions.contains_key(keys::HPF_DISTRICT),
            "档位记录不再进快照：{:?}",
            versions.keys().collect::<Vec<_>>()
        );
        let versions = resolved_versions(&rules, pay(2026, 8), tax(2026, 9)).expect("同上");
        assert_eq!(
            versions[keys::HPF_BOUNDS].1,
            r#"{"upper":"32543.00","lower":"2120.00"}"#,
            "6 月起二类区"
        );
        // 没有档位记录：定不下来，原样带出（装参数那边是 None）
        rules.retain(|version| version.rule_key != keys::HPF_DISTRICT);
        let versions = resolved_versions(&rules, pay(2026, 3), tax(2026, 4)).expect("不报错");
        assert_eq!(versions[keys::HPF_BOUNDS].1, legacy);
    }

    /// 换挡的生效日期（二期方案 5.8 点名的测试，数据用昆明参考第 2、4 节的数）：
    /// 缴费月份是哪个就用哪个的版本——1 月发放的 12 月工资表（税款所属期 2027-01）用 12 月的基数；
    /// 医保基数 9 月换挡、公积金年初换挡 + 9 月上限换挡各一条。
    #[test]
    fn social_versions_are_taken_by_the_contribution_month() {
        let mut rules = social_rules(ym(2026, 1));
        rules.extend(without_social(&reference_rules(ym(2026, 1))));
        // 医保（含养老失业工伤共用）基数 2026-09 换挡：2025 年度 21,789.00 / 4,357.00 → 2026 年度 22,017.00 / 4,403.00。
        // social_rules 里 2026-01 起的那一版是参考值（新数），换挡前的旧数覆盖它
        for version in rules.iter_mut() {
            if version.rule_key == keys::BASE_BOUNDS {
                version.value_text = r#"{"upper":"21789.00","lower":"4357.00"}"#.to_string();
            }
            // 公积金按自然年：2026-01 起是年初的旧数（上限 32,470.00，下限 2,170.00）
            if version.rule_key == keys::HPF_BOUNDS {
                version.value_text = r#"{"upper":"32470.00","lower":"2170.00"}"#.to_string();
            }
        }
        rules.push(rule(
            90,
            keys::BASE_BOUNDS,
            ym(2026, 9),
            r#"{"upper":"22017.00","lower":"4403.00"}"#,
        ));
        rules.push(rule(
            92,
            keys::HPF_BOUNDS,
            ym(2026, 9),
            r#"{"upper":"32543.00","lower":"2270.00"}"#,
        ));
        let bounds_of = |month: PayMonth, tax_period: TaxPeriod| {
            resolve(&rules, month, tax_period)
                .expect("参数齐全")
                .social
                .expect("社保参数装出来了")
        };
        // 8 月的工资表：还是旧基数、公积金的年初版本
        let august = bounds_of(pay(2026, 8), tax(2026, 9));
        assert_eq!(august.insurance_bounds.upper_cents, 2_178_900);
        assert_eq!(august.hpf_bounds.upper_cents, 3_247_000);
        assert_eq!(august.hpf_bounds.lower_cents, 217_000);
        // 9 月的工资表：换挡后的新数
        let september = bounds_of(pay(2026, 9), tax(2026, 10));
        assert_eq!(september.insurance_bounds.upper_cents, 2_201_700);
        assert_eq!(september.hpf_bounds.upper_cents, 3_254_300);
        assert_eq!(september.hpf_bounds.lower_cents, 227_000);
        // 12 月工资 1 月发放：社保按缴费月份（= 工资月份 12 月）取，税款所属期不影响
        let december = bounds_of(pay(2026, 12), tax(2027, 1));
        assert_eq!(december.insurance_bounds.upper_cents, 2_201_700);
        // 生效月当月就用新比例、上月用旧比例（pay_rule::effective 的边界）：失业费率 2026-07 起"恢复"0.8%
        rules.push(rule(
            93,
            keys::RATE_UNEMPLOYMENT,
            ym(2026, 7),
            r#"{"unit":"0.008","person":"0.002"}"#,
        ));
        let june = resolve(&rules, pay(2026, 6), tax(2026, 7))
            .expect("参数齐全")
            .social
            .expect("齐全");
        assert_eq!(
            june.rates.get("unemployment").map(|rates| rates.person),
            Some(Some(dec("0.003"))),
            "6 月还是旧比例"
        );
        let july = resolve(&rules, pay(2026, 7), tax(2026, 8))
            .expect("参数齐全")
            .social
            .expect("齐全");
        assert_eq!(
            july.rates.get("unemployment").map(|rates| rates.person),
            Some(Some(dec("0.002"))),
            "生效月当月用新比例"
        );
    }

    /// 社保键存了版本但值坏：整月报错（`field` 是键），文字指向缴费参数页而不是工资规则页；
    /// `resolved_versions` 和 `resolve` 报同一个错。
    #[test]
    fn a_bad_social_value_errors_the_whole_month_with_the_key() {
        let mut rules = reference_rules(ym(2027, 1));
        rules.push(rule(
            90,
            keys::BASE_BOUNDS,
            ym(2027, 1),
            r#"{"upper":"1","lower":"2"}"#,
        ));
        let error = settle(&rules).expect_err("上下限倒着填要报错");
        assert_eq!(error.field, Some(keys::BASE_BOUNDS));
        assert!(error.message.contains("不能低于"), "{}", error.message);
        assert!(
            error.message.contains("缴费参数") && !error.message.contains("工资规则"),
            "缺参数的错误文案指向缴费参数页：{}",
            error.message
        );
        let expected = Err(settle(&rules).expect_err("同上"));
        assert_eq!(
            resolved_versions(&rules, pay(2027, 3), tax(2027, 3)),
            expected
        );
    }
}
