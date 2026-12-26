//! 二期工资模块的数据结构：十张表对应的结构、枚举、编号类型和编码常量（二期开发方案 3.1、3.2）。
//!
//! 这里只有数据和它们的简单派生方法，不含算薪公式（公式在 [`crate::payroll`]、[`crate::tax`]、
//! [`crate::payroll_run`] 里）。金额一律是整数"分"。工资月份 [`PayMonth`] 和税款所属期 [`TaxPeriod`]
//! 是两个不同的类型，故意不共用一个：把工资月份当成累计月份是二期方案点名的最大风险，类型分开就传不错。
//!
//! 十张表在库里都带创建时间、修改时间和操作人（规范第 5 节），这里的结构体不带这几列——同一期的做法
//! （`Unit`、`Contract` 都不带，只有员工带）：写入时由仓储函数的 `at`、`by` 参数填，读出来也没有地方用。
//! 业务上要看的时间（计算时间、封账时间、录入扣缴端税额的时间、取快照的时间）各有自己的字段。
//!
//! 快照（封账时存的输入）会整个带上 [`PayItem`] 和 [`PayRule`]，所以十个结构都能序列化成 JSON：字段名就是
//! Rust 的字段名，金额是整数"分"，日期和年月写成文本，枚举写成存库文字。读库用的 `parse` 认不出来会兜底；
//! 反序列化认不出来一律报错——快照是程序自己写的，写坏了就是坏了，不猜。后面几个模块的快照结构里
//! 直接用到日期、年月的字段，用 [`day`]、[`year_month`] 这几个模块做文本适配（`#[serde(with = "..")]`）。

use jiff::civil::Date;
use serde::{Deserialize, Deserializer, Serialize, Serializer};

use crate::dates::{self, YearMonth};
use crate::error::DomainError;
use crate::model::codes::status;
use crate::model::{DepartmentId, EmployeeId, ItemStatus, define_id};

// 存库文字 ⇄ 枚举值。as_str 和 ALL 定了之后，读库用的 parse（认不出来兜底）和严格的 from_text 都由它们
// 推出来：十几个枚举不必各写一遍 match，也不会出现 as_str 改了、parse 忘了改的情况。
macro_rules! stored_text {
    ($name:ident => $fallback:ident) => {
        // 文档注释里不能插值，兜底值的名字用 concat! 拼进去（写成一行，rustfmt 对多行的拼接不稳定）
        #[doc = concat!("读库用：认不出来按 `", stringify!($fallback), "` 兜底（领域分册表 1.1）。")]
        pub fn parse(text: &str) -> Self {
            Self::from_text(text).unwrap_or(Self::$fallback)
        }

        stored_text!($name);
    };
    ($name:ident) => {
        /// 严格地认存库文字：认不出来是 `None`，不兜底。可空的枚举列（空串、NULL 表示没有）读库时用它；
        /// 使用者正在填的值要当场告诉他填错了，也用它。
        pub fn from_text(text: &str) -> Option<Self> {
            Self::ALL.into_iter().find(|value| value.as_str() == text)
        }
    };
}

define_id! {
    /// 工资项目的编号。
    PayItemId
}
define_id! {
    /// 一版工资规则参数的编号。
    PayRuleId
}
define_id! {
    /// 一段薪酬标准的编号。
    SalaryStandardId
}
define_id! {
    /// 工资月份的编号。
    PayPeriodId
}
define_id! {
    /// 工资月份里一名名单成员的编号。
    PayMemberId
}
define_id! {
    /// 每人每项金额的编号。
    PayEntryId
}
define_id! {
    /// 一次性发放、补发补扣、税款差额记录的编号。
    PayAdjustmentId
}
define_id! {
    /// 一条扣除记录的编号。
    TaxDeductionId
}
define_id! {
    /// 一条个税期初累计数的编号。
    TaxOpeningId
}
define_id! {
    /// 一行封账快照的编号。
    SnapshotId
}
define_id! {
    /// 一段参保信息的编号。
    SocialEnrollmentId
}
define_id! {
    /// 一段缴费基数的编号。
    SocialBaseId
}
define_id! {
    /// 一笔社保欠款记录的编号。
    SocialArrearsId
}

/// 工资项目的种类（数据字典「工资项目类别」的编码）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PayItemKind {
    /// 输入：从薪酬标准带过来的数（年度薪酬），不进任何合计。
    Input,
    /// 发放项：加进工资的数。
    Earning,
    /// 扣款项：从工资里扣的数。
    Deduction,
    /// 小计：按公式算出来的合计（应发工资、扣款合计……）。
    Subtotal,
    /// 文字：备注这类不是金额的栏目。
    Text,
}

impl PayItemKind {
    /// 全部取值，按字典里的顺序。
    pub const ALL: [PayItemKind; 5] = [
        PayItemKind::Input,
        PayItemKind::Earning,
        PayItemKind::Deduction,
        PayItemKind::Subtotal,
        PayItemKind::Text,
    ];

    /// 存库用的文字（也是字典取值的编码）。
    pub const fn as_str(self) -> &'static str {
        match self {
            PayItemKind::Input => "input",
            PayItemKind::Earning => "earning",
            PayItemKind::Deduction => "deduction",
            PayItemKind::Subtotal => "subtotal",
            PayItemKind::Text => "text",
        }
    }

    stored_text!(PayItemKind => Input);

    /// 界面上的名称。
    pub const fn label(self) -> &'static str {
        match self {
            PayItemKind::Input => "输入",
            PayItemKind::Earning => "发放项",
            PayItemKind::Deduction => "扣款项",
            PayItemKind::Subtotal => "小计",
            PayItemKind::Text => "文字",
        }
    }
}

/// 工资项目的数值来源。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PaySource {
    /// 从档案带过来。
    Employee,
    /// 薪酬标准。
    Standard,
    /// 手工录入。
    Manual,
    /// 按公式算。
    Formula,
}

impl PaySource {
    /// 全部取值。
    pub const ALL: [PaySource; 4] = [
        PaySource::Employee,
        PaySource::Standard,
        PaySource::Manual,
        PaySource::Formula,
    ];

    /// 存库用的文字。
    pub const fn as_str(self) -> &'static str {
        match self {
            PaySource::Employee => "employee",
            PaySource::Standard => "standard",
            PaySource::Manual => "manual",
            PaySource::Formula => "formula",
        }
    }

    stored_text!(PaySource => Manual);

    /// 界面上的名称。
    pub const fn label(self) -> &'static str {
        match self {
            PaySource::Employee => "从档案带过来",
            PaySource::Standard => "薪酬标准",
            PaySource::Manual => "手工录入",
            PaySource::Formula => "按公式算",
        }
    }
}

/// 公式槽。含义固定（见 `payroll_run::calculate`），每个槽在启用的项目里只能有一个。
///
/// 第 1 步的十个槽是必需的：整月检查要求每个槽都恰有一个启用的项目（[`PayFormula::REQUIRED`]）。
/// 二期第 2 步加的五个社保槽是**可选**的：项目还是"手工项"时（没有启用自动计算的库）槽是空的，
/// 使用者点"启用自动计算"之后项目才带上公式（二期第 2 步开发方案 0.5、1.2）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PayFormula {
    /// 固定工资：年度薪酬 × 固定工资比例。
    FixedFromAnnual,
    /// 预发绩效：年度薪酬 × 预发比例。
    AdvanceFromAnnual,
    /// 固定发放额：薪酬标准的月金额。
    StandardAmount,
    /// 应发工资。
    Gross,
    /// 养老保险个人部分：基数 × 个人比例（缴费月份）。
    SocialPension,
    /// 失业保险个人部分：基数 × 个人比例。
    SocialUnemployment,
    /// 医疗保险个人部分：基数 × 个人比例。
    SocialMedical,
    /// 大病医疗固定加项：每人每月的固定金额，不乘基数。
    SocialCriticalIllness,
    /// 住房公积金个人部分：基数 × 缴存比例。
    SocialHpf,
    /// 代扣代缴社保公积金合计。
    SocialTotal,
    /// 代扣个人所得税。
    IncomeTax,
    /// 扣款合计。
    DeductionTotal,
    /// 税后工资。
    AfterTax,
    /// 代扣工会经费。
    UnionFee,
    /// 实发工资。
    NetPay,
}

impl PayFormula {
    /// 全部公式槽，按算薪的先后顺序（五个社保槽在应发工资之后、社保合计之前）。
    pub const ALL: [PayFormula; 15] = [
        PayFormula::FixedFromAnnual,
        PayFormula::AdvanceFromAnnual,
        PayFormula::StandardAmount,
        PayFormula::Gross,
        PayFormula::SocialPension,
        PayFormula::SocialUnemployment,
        PayFormula::SocialMedical,
        PayFormula::SocialCriticalIllness,
        PayFormula::SocialHpf,
        PayFormula::SocialTotal,
        PayFormula::IncomeTax,
        PayFormula::DeductionTotal,
        PayFormula::AfterTax,
        PayFormula::UnionFee,
        PayFormula::NetPay,
    ];

    /// 整月检查要求"槽必须齐"的那十个必需槽：第 1 步原有的全部公式槽。
    ///
    /// 五个社保槽不在其中——第 1 步封账月份的快照里 K～P 还是手工项、没有这五个槽，
    /// 完整性检查若扩成 15 项，旧快照直接报"缺少公式"复算不了（二期第 2 步开发方案 1.2）。
    pub const REQUIRED: [PayFormula; 10] = [
        PayFormula::FixedFromAnnual,
        PayFormula::AdvanceFromAnnual,
        PayFormula::StandardAmount,
        PayFormula::Gross,
        PayFormula::SocialTotal,
        PayFormula::IncomeTax,
        PayFormula::DeductionTotal,
        PayFormula::AfterTax,
        PayFormula::UnionFee,
        PayFormula::NetPay,
    ];

    /// 五个社保槽，按 K、M、O（主体）、大病（并入 O）、P 的对应关系；槽 → 险种的对应见
    /// `payroll_run` 第 4.5 步。项目还是手工项时这些槽没有启用的项目，计算时自然跳过。
    pub const SOCIAL_SLOTS: [PayFormula; 5] = [
        PayFormula::SocialPension,
        PayFormula::SocialUnemployment,
        PayFormula::SocialMedical,
        PayFormula::SocialCriticalIllness,
        PayFormula::SocialHpf,
    ];

    /// 存库用的文字。
    pub const fn as_str(self) -> &'static str {
        match self {
            PayFormula::FixedFromAnnual => "fixed_from_annual",
            PayFormula::AdvanceFromAnnual => "advance_from_annual",
            PayFormula::StandardAmount => "standard_amount",
            PayFormula::Gross => "gross",
            PayFormula::SocialPension => "social_pension",
            PayFormula::SocialUnemployment => "social_unemployment",
            PayFormula::SocialMedical => "social_medical",
            PayFormula::SocialCriticalIllness => "social_critical_illness",
            PayFormula::SocialHpf => "social_hpf",
            PayFormula::SocialTotal => "social_total",
            PayFormula::IncomeTax => "income_tax",
            PayFormula::DeductionTotal => "deduction_total",
            PayFormula::AfterTax => "after_tax",
            PayFormula::UnionFee => "union_fee",
            PayFormula::NetPay => "net_pay",
        }
    }

    // 公式槽没有"兜底成一个别的公式"的道理：认不出来就是没有公式，所以只给严格的 from_text。
    stored_text!(PayFormula);

    /// 界面上的名称（说清这一槽算的是什么）。
    pub const fn label(self) -> &'static str {
        match self {
            PayFormula::FixedFromAnnual => "固定工资：年度薪酬 × 固定工资比例",
            PayFormula::AdvanceFromAnnual => "预发绩效：年度薪酬 × 预发比例",
            PayFormula::StandardAmount => "固定发放额：薪酬标准的月金额",
            PayFormula::Gross => "应发工资：计入应发的各项相加减",
            PayFormula::SocialPension => "代扣养老：缴费基数 × 个人比例",
            PayFormula::SocialUnemployment => "代扣失业：缴费基数 × 个人比例",
            PayFormula::SocialMedical => "代扣医疗基本险：缴费基数 × 个人比例",
            PayFormula::SocialCriticalIllness => "大病医疗：每人每月的固定金额",
            PayFormula::SocialHpf => "代缴公积金：缴费基数 × 缴存比例",
            PayFormula::SocialTotal => "代扣代缴社保公积金合计",
            PayFormula::IncomeTax => "代扣个人所得税：累计预扣法",
            PayFormula::DeductionTotal => "扣款合计：社保公积金合计 ＋ 个人所得税",
            PayFormula::AfterTax => "税后工资：应发工资 − 扣款合计",
            PayFormula::UnionFee => "代扣工会经费",
            PayFormula::NetPay => "实发工资",
        }
    }
}

/// 计税属性。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TaxAttribute {
    /// 与计税无关。
    None,
    /// 计入应税收入。
    Taxable,
    /// 税前扣除的三险一金个人部分。
    PreTaxInsurance,
    /// 其他扣除。
    OtherDeduction,
}

impl TaxAttribute {
    /// 全部取值。
    pub const ALL: [TaxAttribute; 4] = [
        TaxAttribute::None,
        TaxAttribute::Taxable,
        TaxAttribute::PreTaxInsurance,
        TaxAttribute::OtherDeduction,
    ];

    /// 存库用的文字。
    pub const fn as_str(self) -> &'static str {
        match self {
            TaxAttribute::None => "none",
            TaxAttribute::Taxable => "taxable",
            TaxAttribute::PreTaxInsurance => "pre_tax_insurance",
            TaxAttribute::OtherDeduction => "other_deduction",
        }
    }

    stored_text!(TaxAttribute => None);

    /// 界面上的名称。
    pub const fn label(self) -> &'static str {
        match self {
            TaxAttribute::None => "与计税无关",
            TaxAttribute::Taxable => "计入应税收入",
            TaxAttribute::PreTaxInsurance => "税前扣除的三险一金",
            TaxAttribute::OtherDeduction => "其他扣除",
        }
    }
}

/// 取整方法。金额为负时"向下"是负无穷方向、"向上"是正无穷方向（领域分册 〇 的约定）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RoundMethod {
    /// 四舍五入，五也进位（远离零）。
    HalfUp,
    /// 向下。
    Floor,
    /// 向上。
    Ceil,
}

impl RoundMethod {
    /// 全部取值。
    pub const ALL: [RoundMethod; 3] = [RoundMethod::HalfUp, RoundMethod::Floor, RoundMethod::Ceil];

    /// 存库用的文字。
    pub const fn as_str(self) -> &'static str {
        match self {
            RoundMethod::HalfUp => "half_up",
            RoundMethod::Floor => "floor",
            RoundMethod::Ceil => "ceil",
        }
    }

    stored_text!(RoundMethod => HalfUp);

    /// 界面上的名称。
    pub const fn label(self) -> &'static str {
        match self {
            RoundMethod::HalfUp => "四舍五入",
            RoundMethod::Floor => "向下",
            RoundMethod::Ceil => "向上",
        }
    }
}

/// 工资项目的取整方式：到分（等于不取整）；到元、到十元各带一种取整方法。
///
/// 快照和 JSON 里写成它的存库文字（`cent`、`yuan:half_up`、`ten_yuan:floor`……）。解码认不出来时报错，
/// 不像读库的 [`Self::parse`] 那样兜底：快照是程序自己写的，写坏了就是坏了。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(into = "String", try_from = "String")]
pub enum Rounding {
    /// 到分。
    Cent,
    /// 到元。
    Yuan(RoundMethod),
    /// 到十元。
    TenYuan(RoundMethod),
}

impl Rounding {
    /// 全部七种写法。
    pub const ALL: [Rounding; 7] = [
        Rounding::Cent,
        Rounding::Yuan(RoundMethod::HalfUp),
        Rounding::Yuan(RoundMethod::Floor),
        Rounding::Yuan(RoundMethod::Ceil),
        Rounding::TenYuan(RoundMethod::HalfUp),
        Rounding::TenYuan(RoundMethod::Floor),
        Rounding::TenYuan(RoundMethod::Ceil),
    ];

    /// 存库用的文字。
    pub const fn as_str(self) -> &'static str {
        match self {
            Rounding::Cent => "cent",
            Rounding::Yuan(RoundMethod::HalfUp) => "yuan:half_up",
            Rounding::Yuan(RoundMethod::Floor) => "yuan:floor",
            Rounding::Yuan(RoundMethod::Ceil) => "yuan:ceil",
            Rounding::TenYuan(RoundMethod::HalfUp) => "ten_yuan:half_up",
            Rounding::TenYuan(RoundMethod::Floor) => "ten_yuan:floor",
            Rounding::TenYuan(RoundMethod::Ceil) => "ten_yuan:ceil",
        }
    }

    stored_text!(Rounding => Cent);

    /// 界面上的名称。
    pub const fn label(self) -> &'static str {
        match (self, self.method()) {
            (Rounding::Cent, _) => "到分",
            (Rounding::Yuan(_), RoundMethod::HalfUp) => "到元、四舍五入",
            (Rounding::Yuan(_), RoundMethod::Floor) => "到元、向下",
            (Rounding::Yuan(_), RoundMethod::Ceil) => "到元、向上",
            (Rounding::TenYuan(_), RoundMethod::HalfUp) => "到十元、四舍五入",
            (Rounding::TenYuan(_), RoundMethod::Floor) => "到十元、向下",
            (Rounding::TenYuan(_), RoundMethod::Ceil) => "到十元、向上",
        }
    }

    /// 取整到的单位是多少"分"：到分 1、到元 100、到十元 1000。
    pub const fn unit_cents(self) -> i64 {
        match self {
            Rounding::Cent => 1,
            Rounding::Yuan(_) => 100,
            Rounding::TenYuan(_) => 1000,
        }
    }

    /// 用的取整方法；到分等于不取整，按四舍五入报出（`money::round_to_multiple` 在单位是 1 时三种方法原样返回）。
    pub const fn method(self) -> RoundMethod {
        match self {
            Rounding::Cent => RoundMethod::HalfUp,
            Rounding::Yuan(method) | Rounding::TenYuan(method) => method,
        }
    }
}

impl From<Rounding> for String {
    fn from(value: Rounding) -> Self {
        value.as_str().to_string()
    }
}

impl TryFrom<String> for Rounding {
    type Error = DomainError;

    fn try_from(text: String) -> Result<Self, Self::Error> {
        Self::from_text(&text).ok_or_else(|| {
            DomainError::general(format!(
                "取整方式「{text}」认不出，只认 cent、yuan:half_up 这样的七种写法"
            ))
        })
    }
}

/// 薪酬标准和名单口径的发法。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PayMethod {
    /// 年薪制：按年度薪酬乘比例发。
    Annual,
    /// 固定月金额。
    Monthly,
}

impl PayMethod {
    /// 全部取值。
    pub const ALL: [PayMethod; 2] = [PayMethod::Annual, PayMethod::Monthly];

    /// 存库用的文字。
    pub const fn as_str(self) -> &'static str {
        match self {
            PayMethod::Annual => "annual",
            PayMethod::Monthly => "monthly",
        }
    }

    stored_text!(PayMethod => Annual);

    /// 界面上的名称。
    pub const fn label(self) -> &'static str {
        match self {
            PayMethod::Annual => "年薪制",
            PayMethod::Monthly => "固定月金额",
        }
    }
}

/// 薪酬标准这一段是怎么来的。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StandardSource {
    /// 手工登记或导入。
    Manual,
    /// 办内退时由内退信息表的税前数自动生成。
    EarlyRetirement,
}

impl StandardSource {
    /// 全部取值。
    pub const ALL: [StandardSource; 2] = [StandardSource::Manual, StandardSource::EarlyRetirement];

    /// 存库用的文字。
    pub const fn as_str(self) -> &'static str {
        match self {
            StandardSource::Manual => "manual",
            StandardSource::EarlyRetirement => "early_retirement",
        }
    }

    stored_text!(StandardSource => Manual);

    /// 界面上的名称。
    pub const fn label(self) -> &'static str {
        match self {
            StandardSource::Manual => "手工登记",
            StandardSource::EarlyRetirement => "办内退时生成",
        }
    }
}

/// 工资月份的状态。认不出来的状态按已封账处理：宁可拦住修改，也不放开（红线 4）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PeriodStatus {
    /// 编辑中。
    Open,
    /// 已封账：确认发放之后锁定，更正只能在之后的月份做补发或补扣。
    Closed,
    /// 误建的月份，只做标记不删除。
    Voided,
}

impl PeriodStatus {
    /// 全部取值。
    pub const ALL: [PeriodStatus; 3] = [
        PeriodStatus::Open,
        PeriodStatus::Closed,
        PeriodStatus::Voided,
    ];

    /// 存库用的文字。
    pub const fn as_str(self) -> &'static str {
        match self {
            PeriodStatus::Open => "open",
            PeriodStatus::Closed => "closed",
            PeriodStatus::Voided => "voided",
        }
    }

    stored_text!(PeriodStatus => Closed);

    /// 界面上的名称。
    pub const fn label(self) -> &'static str {
        match self {
            PeriodStatus::Open => "编辑中",
            PeriodStatus::Closed => "已封账",
            PeriodStatus::Voided => "已作废",
        }
    }
}

/// 名单里的人是怎么进来的。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum JoinSource {
    /// 按状态的规则带出。
    Rule,
    /// 手工加入。
    Manual,
}

impl JoinSource {
    /// 全部取值。
    pub const ALL: [JoinSource; 2] = [JoinSource::Rule, JoinSource::Manual];

    /// 存库用的文字。
    pub const fn as_str(self) -> &'static str {
        match self {
            JoinSource::Rule => "rule",
            JoinSource::Manual => "manual",
        }
    }

    stored_text!(JoinSource => Rule);

    /// 界面上的名称。
    pub const fn label(self) -> &'static str {
        match self {
            JoinSource::Rule => "按状态的规则带出",
            JoinSource::Manual => "手工加入",
        }
    }
}

/// 每人每项金额的来源。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EntryOrigin {
    /// 手工录入。
    Manual,
    /// 系统写入：来源是公式或薪酬标准的项目，年度薪酬也在内。
    Calculated,
    /// 计算项被手工改过（第 1 步只有个人所得税 R）。
    Override,
}

impl EntryOrigin {
    /// 全部取值。
    pub const ALL: [EntryOrigin; 3] = [
        EntryOrigin::Manual,
        EntryOrigin::Calculated,
        EntryOrigin::Override,
    ];

    /// 存库用的文字。
    pub const fn as_str(self) -> &'static str {
        match self {
            EntryOrigin::Manual => "manual",
            EntryOrigin::Calculated => "calculated",
            EntryOrigin::Override => "override",
        }
    }

    stored_text!(EntryOrigin => Manual);

    /// 界面上的名称。
    pub const fn label(self) -> &'static str {
        match self {
            EntryOrigin::Manual => "手工录入",
            EntryOrigin::Calculated => "系统写入",
            EntryOrigin::Override => "手工改过",
        }
    }
}

/// 一次性发放和补差的种类。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AdjustmentKind {
    /// 一次性发放。
    OneOff,
    /// 补发。
    BackPay,
    /// 补扣。
    BackDeduct,
    /// 税款差额：封账后发现的个税差异，挂在编辑中的月份上（补充口径 C）。
    TaxDifference,
}

impl AdjustmentKind {
    /// 全部取值。
    pub const ALL: [AdjustmentKind; 4] = [
        AdjustmentKind::OneOff,
        AdjustmentKind::BackPay,
        AdjustmentKind::BackDeduct,
        AdjustmentKind::TaxDifference,
    ];

    /// 存库用的文字。
    pub const fn as_str(self) -> &'static str {
        match self {
            AdjustmentKind::OneOff => "one_off",
            AdjustmentKind::BackPay => "back_pay",
            AdjustmentKind::BackDeduct => "back_deduct",
            AdjustmentKind::TaxDifference => "tax_difference",
        }
    }

    stored_text!(AdjustmentKind => OneOff);

    /// 界面上的名称。
    pub const fn label(self) -> &'static str {
        match self {
            AdjustmentKind::OneOff => "一次性发放",
            AdjustmentKind::BackPay => "补发",
            AdjustmentKind::BackDeduct => "补扣",
            AdjustmentKind::TaxDifference => "税款差额",
        }
    }
}

/// 一次性发放和补差的计税方式。认不出来时宁可多计收入：多扣的税年度汇算能退，漏计的收入退不回来。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TaxMethod {
    /// 并入当月。
    Merged,
    /// 单独计税（视"奖金单独计税"的答复，第 1 步还没有做）。
    Separate,
    /// 不计税；税款差额固定是它。
    None,
}

impl TaxMethod {
    /// 全部取值。
    pub const ALL: [TaxMethod; 3] = [TaxMethod::Merged, TaxMethod::Separate, TaxMethod::None];

    /// 存库用的文字。
    pub const fn as_str(self) -> &'static str {
        match self {
            TaxMethod::Merged => "merged",
            TaxMethod::Separate => "separate",
            TaxMethod::None => "none",
        }
    }

    stored_text!(TaxMethod => Merged);

    /// 界面上的名称。
    pub const fn label(self) -> &'static str {
        match self {
            TaxMethod::Merged => "并入当月",
            TaxMethod::Separate => "单独计税",
            TaxMethod::None => "不计税",
        }
    }
}

/// 不计税的名目。没有兜底值：认不出来就是没有名目，所以只有严格的 [`Self::from_text`]。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NoTaxCategory {
    /// 退票重发。
    Reissue,
    /// 退还多扣的税款。
    RefundTax,
    /// 补收少扣的税款。
    CollectTax,
    /// 补扣欠扣。
    Arrears,
}

impl NoTaxCategory {
    /// 全部取值。
    pub const ALL: [NoTaxCategory; 4] = [
        NoTaxCategory::Reissue,
        NoTaxCategory::RefundTax,
        NoTaxCategory::CollectTax,
        NoTaxCategory::Arrears,
    ];

    /// 存库用的文字。
    pub const fn as_str(self) -> &'static str {
        match self {
            NoTaxCategory::Reissue => "reissue",
            NoTaxCategory::RefundTax => "refund_tax",
            NoTaxCategory::CollectTax => "collect_tax",
            NoTaxCategory::Arrears => "arrears",
        }
    }

    stored_text!(NoTaxCategory);

    /// 界面上的名称。
    pub const fn label(self) -> &'static str {
        match self {
            NoTaxCategory::Reissue => "退票重发",
            NoTaxCategory::RefundTax => "退还多扣的税款",
            NoTaxCategory::CollectTax => "补收少扣的税款",
            NoTaxCategory::Arrears => "补扣欠扣",
        }
    }
}

/// 挂在数据字典「在岗状态」取值上的工资口径：这个人进不进工资表、按哪一种发法。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PayPolicy {
    /// 年薪制。
    Annual,
    /// 固定月金额。
    Monthly,
    /// 不进工资表。
    Excluded,
}

impl PayPolicy {
    /// 全部取值。
    pub const ALL: [PayPolicy; 3] = [PayPolicy::Annual, PayPolicy::Monthly, PayPolicy::Excluded];

    /// 存库用的文字（属性 JSON 里写的）。
    pub const fn as_str(self) -> &'static str {
        match self {
            PayPolicy::Annual => "annual",
            PayPolicy::Monthly => "monthly",
            PayPolicy::Excluded => "excluded",
        }
    }

    stored_text!(PayPolicy => Excluded);

    /// 界面上的名称。
    pub const fn label(self) -> &'static str {
        match self {
            PayPolicy::Annual => "年薪制",
            PayPolicy::Monthly => "固定月金额",
            PayPolicy::Excluded => "不进工资表",
        }
    }
}

/// 社保公积金的险种。集合是法定的六项，不开放增删（与二期方案 6.1"预留社保险种字典"的差别记在
/// 二期第 2 步开发方案 1.2：要字典时改模块），所以不做数据字典，存库文字就是这里的编码。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SocialKind {
    /// 职工基本养老保险。
    Pension,
    /// 职工基本医疗保险（昆明已并入生育保险）。
    Medical,
    /// 失业保险。
    Unemployment,
    /// 生育保险（昆明已并入医保，费率的拆分未核实）。
    Maternity,
    /// 工伤保险（个人不缴）。
    Injury,
    /// 住房公积金。
    Hpf,
}

impl SocialKind {
    /// 全部取值，按参保信息页的显示顺序。
    pub const ALL: [SocialKind; 6] = [
        SocialKind::Pension,
        SocialKind::Medical,
        SocialKind::Unemployment,
        SocialKind::Maternity,
        SocialKind::Injury,
        SocialKind::Hpf,
    ];

    /// 存库用的文字（表 `social_enrollment.kind`、`social_base.kind` 的列值）。
    pub const fn as_str(self) -> &'static str {
        match self {
            SocialKind::Pension => "pension",
            SocialKind::Medical => "medical",
            SocialKind::Unemployment => "unemployment",
            SocialKind::Maternity => "maternity",
            SocialKind::Injury => "injury",
            SocialKind::Hpf => "hpf",
        }
    }

    // 险种认不出不能兜底成别的险种：算出来的代扣会张冠李戴，所以只给严格的 from_text。
    stored_text!(SocialKind);

    /// 界面上的名称。
    pub const fn label(self) -> &'static str {
        match self {
            SocialKind::Pension => "养老保险",
            SocialKind::Medical => "医疗保险",
            SocialKind::Unemployment => "失业保险",
            SocialKind::Maternity => "生育保险",
            SocialKind::Injury => "工伤保险",
            SocialKind::Hpf => "住房公积金",
        }
    }

    /// 个人要不要缴：工伤、生育只有单位部分，不出现在工资表 K～P 里（0.2 第 13 条）。
    pub const fn paid_by_person(self) -> bool {
        matches!(
            self,
            SocialKind::Pension | SocialKind::Medical | SocialKind::Unemployment | SocialKind::Hpf
        )
    }
}

/// 参保状态：这个险种这个人由谁缴（每人每险种一段参保信息上的一栏）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EnrollStatus {
    /// 本单位缴：工资表对应的代扣格按基数和比例算。
    Own,
    /// 其他单位缴：本单位对应的代扣格不出数（答复③的口径；L/N 两项仍手工）。
    OtherUnit,
    /// 不缴：这一险种这个人不参保，代扣格不出数。
    None,
}

impl EnrollStatus {
    /// 全部取值。
    pub const ALL: [EnrollStatus; 3] = [
        EnrollStatus::Own,
        EnrollStatus::OtherUnit,
        EnrollStatus::None,
    ];

    /// 存库用的文字（表 `social_enrollment.status` 的列值）。
    pub const fn as_str(self) -> &'static str {
        match self {
            EnrollStatus::Own => "own",
            EnrollStatus::OtherUnit => "other_unit",
            EnrollStatus::None => "none",
        }
    }

    // 参保状态认不出不能兜底：算错一个状态就是多扣或漏扣，所以只给严格的 from_text。
    stored_text!(EnrollStatus);

    /// 界面上的名称。
    pub const fn label(self) -> &'static str {
        match self {
            EnrollStatus::Own => "本单位缴",
            EnrollStatus::OtherUnit => "其他单位缴",
            EnrollStatus::None => "不缴",
        }
    }
}

/// 一笔社保欠款是怎么记下的（表 `social_arrears.source` 的列值）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ArrearsSource {
    /// 计算时自动记（实发为负或当月不计发的人）；重算时程序整批重写这种记录。
    Auto,
    /// 手工登记（本人交现金收回、离职结算等不从工资扣的场景也走台账）。
    Manual,
}

impl ArrearsSource {
    /// 全部取值。
    pub const ALL: [ArrearsSource; 2] = [ArrearsSource::Auto, ArrearsSource::Manual];

    /// 存库用的文字。
    pub const fn as_str(self) -> &'static str {
        match self {
            ArrearsSource::Auto => "auto",
            ArrearsSource::Manual => "manual",
        }
    }

    stored_text!(ArrearsSource => Manual);

    /// 界面上的名称。
    pub const fn label(self) -> &'static str {
        match self {
            ArrearsSource::Auto => "计算自动记",
            ArrearsSource::Manual => "手工登记",
        }
    }
}

/// 工资项目及其属性（表 `pay_item`，二期开发方案 3.1.1）。封账快照整个带上它，所以能序列化。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PayItem {
    pub id: PayItemId,
    /// 程序用的稳定编码（预置的见 [`codes::pay_item`]），预置后不再改；界面上不显示。
    pub code: String,
    /// 列名，用 HR 的日常用语，可改。
    pub name: String,
    /// 种类，存数据字典「工资项目类别」的编码。
    pub kind: PayItemKind,
    /// 数值从哪里来。
    pub source: PaySource,
    /// 公式槽；非计算项为空。
    pub formula: Option<PayFormula>,
    /// 是否计入应发工资（J）。
    pub in_gross: bool,
    /// 是否计入"代扣代缴社保公积金合计"（Q）。
    pub in_social_total: bool,
    /// 计税属性。
    pub tax_attribute: TaxAttribute,
    /// 是否计入工会经费基数。
    pub in_union_base: bool,
    /// 取整方式。
    pub rounding: Rounding,
    /// 导出时对应现行表的列字母（B～W）；空表示不导出。两个项目可以对应同一列（大病医疗并入医疗那一列）。
    pub export_column: String,
    /// 导出时的表头文字；空着用 `name`。两个项目并成一列时由排在前的项目提供表头。
    pub export_header: String,
    /// 显示顺序。
    pub sort_order: u32,
    /// 停用后历史数据仍显示原名称。
    pub status: ItemStatus,
    /// 预置且程序依赖的项目：不能停用；编码、种类、来源、公式不能改，其余可改。
    pub builtin: bool,
    /// 说明。
    pub note: String,
}

/// 保存工资项目之前的属性检查：扣款项不能同时勾"计入应发"和"计入社保合计"——这样它会在应发工资里减一次、
/// 又经社保合计再减一次，实发就错了。带公式的项目四个属性不能改这一条由服务层拦，这里不管。
///
/// 出错时 `field` 是 `in_social_total`，界面把提示放到"计入社保合计"那个勾选框下面。
pub fn check_item_attrs(item: &PayItem) -> Result<(), DomainError> {
    if item.kind == PayItemKind::Deduction && item.in_gross && item.in_social_total {
        return Err(DomainError::new(
            "in_social_total",
            format!(
                "「{}」是扣款项，不能同时勾选\"计入应发\"和\"计入社保合计\"：这样它会在应发工资里扣一次、\
                 又经社保合计再扣一次，实发工资就少了。请去掉其中一个勾选。",
                item.name
            ),
        ));
    }
    Ok(())
}

/// 一版工资规则参数（表 `pay_rule`，二期开发方案 3.1.2）。同一个键可以有多条，每条带生效月份。
/// 封账快照带着算工资时用到的每一版，所以能序列化。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PayRule {
    pub id: PayRuleId,
    /// 参数的键，必须是 `pay_rule::RULES` 里登记过的（二期开发方案 3.5）。
    pub rule_key: String,
    /// 从哪个月起管用；比的是这一类参数按哪种月份取值的那种月份（二期开发方案 2.4）。
    #[serde(with = "crate::pay_model::year_month")]
    pub effective_from: YearMonth,
    /// 值的原文：比例写成十进制小数文本（`0.40`），金额写成元（`5000.00`），结构化的写 JSON。
    /// 快照里不把它转成数——复算时走同一个 `resolve`、同一套校验。
    pub value_text: String,
    /// 说明（例如依据哪份文件）。
    pub note: String,
    /// 作废（登记错了的版本）；作废的版本取值时跳过。
    pub voided: bool,
}

/// 一段薪酬标准：某人自某月起按哪一种发法、金额多少（表 `salary_standard`，二期开发方案 3.1.3）。
/// 一个人可以有多段，各段不能在时间上重叠（`payroll::check_segments`）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SalaryStandard {
    pub id: SalaryStandardId,
    pub employee_id: EmployeeId,
    /// 发法。
    pub method: PayMethod,
    /// 生效月份，一律是某月的 1 日。
    #[serde(with = "crate::pay_model::year_month")]
    pub effective_from: YearMonth,
    /// 截止月份（含）；空表示一直有效。
    #[serde(with = "crate::pay_model::optional_year_month")]
    pub effective_to: Option<YearMonth>,
    /// 年薪制是年度薪酬（税前、含年终部分、不含单位缴费），固定月金额是每月金额；单位"分"，不能为负。
    pub amount_cents: i64,
    /// 这一段是怎么来的。
    pub source: StandardSource,
    pub note: String,
    pub voided: bool,
}

/// 一个工资月份（表 `pay_period`，二期开发方案 3.1.4）。一月一期。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PayPeriod {
    pub id: PayPeriodId,
    /// 工资月份（劳动对应的月份）。
    pub month: PayMonth,
    /// 计划发放日期。新建月份时填；封账时写成封账时填的那个日期，之后不再改（更正的是 `actual_pay_date`）。
    #[serde(with = "crate::pay_model::day")]
    pub planned_pay_date: Date,
    /// 实际发放日期；和计划的不一样时在封账后更正，没更正过为空。
    #[serde(with = "crate::pay_model::optional_day")]
    pub actual_pay_date: Option<Date>,
    /// 税款所属期。新建时按计划发放日期带出，可以改。
    pub tax_period: TaxPeriod,
    /// 状态。
    pub status: PeriodStatus,
    /// 作废原因，作废时必填。
    pub void_reason: String,
    /// 作废的时间、操作人；没作废过是空串。
    pub voided_at: String,
    pub voided_by: String,
    /// 最近一次计算的时间（`YYYY-MM-DD HH:MM:SS`）；没算过为空。
    pub calculated_at: Option<String>,
    /// 最近一次计算的操作人。
    pub calculated_by: String,
    /// 最近一次计算用到的参数版本（键 → 生效月份和值，JSON 文本）；封账时定稿。
    pub rule_versions_json: String,
    /// 封账的时间、操作人；没封账是空串。
    pub closed_at: String,
    pub closed_by: String,
    /// 封账说明（例如没法在封账前拿到扣缴端数的原因）。
    pub close_note: String,
}

/// 工资月份名单里的一名成员（表 `pay_member`，二期开发方案 3.1.5）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PayMember {
    pub id: PayMemberId,
    pub period_id: PayPeriodId,
    pub employee_id: EmployeeId,
    /// 名单口径"按哪一种发法"，取名单时带出。
    pub pay_method: PayMethod,
    /// 本月是否计发。
    pub included: bool,
    /// 不计发的原因，存数据字典「不计发原因」的编码；不计发时必填。
    pub off_reason: String,
    /// 补充说明。
    pub off_note: String,
    /// 怎么进名单的。
    pub joined_by: JoinSource,
    /// 还在名单里。"重新取名单"后不再符合条件的人是 `false`，不删除；他的手工项留着但不参与计算和导出。
    pub active: bool,
    /// 取名单时算出的"这个月月末所在的部门"。
    pub department_id: Option<DepartmentId>,
    /// 本期在扣缴端算出的税额（录入或导入）；没录为空。它属于税款所属期：同一期有几份工资表时录在后一笔上。
    pub agent_tax_cents: Option<i64>,
    /// 录入扣缴端税额的时间、操作人；没录过是空串。
    pub agent_tax_at: String,
    pub agent_tax_by: String,
    /// 扣缴端税额的来源：`typed`（手工录入）或 `imported`（从文件导入）；没录过是空串。
    pub agent_tax_source: String,
    /// 实发为负时手工处理的说明。
    pub negative_note: String,
}

/// 每人每项的金额（表 `pay_entry`，二期开发方案 3.1.6）。手工录入的和算出来的都存这里。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PayEntry {
    pub id: PayEntryId,
    pub member_id: PayMemberId,
    pub item_id: PayItemId,
    /// 生效的值：手工项是录入的数，计算项是算出来的数，个人所得税被按扣缴端的数改过时是扣缴端的数。
    /// 文字项为空。
    pub amount_cents: Option<i64>,
    /// 系统自己算出来的数；只有被手工改过的计算项（`origin` 是 [`EntryOrigin::Override`]）才和 `amount_cents` 不同。
    pub system_cents: Option<i64>,
    /// 文字项（备注）的内容。
    pub text_value: String,
    /// 这个数是从哪里来的。
    pub origin: EntryOrigin,
}

/// 一笔一次性发放、补发、补扣或税款差额（表 `pay_adjustment`，二期开发方案 3.1.7）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PayAdjustment {
    pub id: PayAdjustmentId,
    /// 发放在哪个工资月份；必须是编辑中的月份。
    pub period_id: PayPeriodId,
    pub employee_id: EmployeeId,
    pub kind: AdjustmentKind,
    /// 带符号，单位"分"：正数是发，负数是扣。补发必须为正，补扣必须为负，一次性发放不能为 0；
    /// 税款差额可正可负（正数是退还多扣的税款，负数是补收少扣的税款）。
    pub amount_cents: i64,
    /// 计税方式；税款差额固定是"不计税"。
    pub tax_method: TaxMethod,
    /// 不计税时的名目；计税方式不是"不计税"时为空。税款差额的名目只能是退还多扣或补收少扣的税款。
    pub category: Option<NoTaxCategory>,
    /// 是否计入应发（默认不计）。不计税的记录和税款差额一律是 `false`。
    pub in_gross: bool,
    /// 是否计入工会经费基数（默认不计）。不计税的记录和税款差额一律是 `false`。
    pub in_union_base: bool,
    /// 原因，必填。
    pub reason: String,
    /// 关联的原月份：补发、补扣必填且不能是本月；一次性发放可空；税款差额必须是一个已封账的月份。
    /// 补扣社保欠款的补差是多月累积的，不对应单一原月份，允许为空（二期第 2 步开发方案 1.4.4）。
    pub origin_period_id: Option<PayPeriodId>,
    /// 是否程序自动生成的"补扣欠款"记录（二期第 2 步开发方案 1.1）：重算时程序可以整批重写这种记录；
    /// 使用者手工登记的补差永远是 `false`。第 2 步迁移 005 追加的列，早于它的记录读出来是 `false`。
    pub auto: bool,
    /// 登记错了可以作废，但所属月份已封账的不能。
    pub voided: bool,
}

/// 一条专项附加扣除或其他扣除的记录（表 `tax_deduction`，二期开发方案 3.1.8）。
/// 扣除记录本身不进快照，快照里只有本笔认领的月合计。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaxDeduction {
    pub id: TaxDeductionId,
    pub employee_id: EmployeeId,
    /// 存数据字典「扣除项目」的编码。
    pub kind: String,
    /// 每月扣除金额，单位"分"，不能为负。
    pub amount_cents: i64,
    /// 起始的税款所属期。
    pub start_month: TaxPeriod,
    /// 结束的税款所属期（含）；空表示一直有效。
    pub end_month: Option<TaxPeriod>,
    pub note: String,
    pub voided: bool,
}

/// 一条个税期初累计数：启用不在年度第一个税款所属期时，某人"本年度截至上一期"的累计数
/// （表 `tax_opening`，二期开发方案 3.1.9）。没有作废：录错了直接改这一条。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaxOpening {
    pub id: TaxOpeningId,
    pub employee_id: EmployeeId,
    /// 纳税年度。
    pub tax_year: i16,
    /// 截至哪个税款所属期（含这一期）。
    pub as_of_month: TaxPeriod,
    /// 累计收入。
    pub cumulative_income_cents: i64,
    /// 累计专项扣除（三险一金个人部分）。
    pub cumulative_special_deduction_cents: i64,
    /// 累计专项附加扣除和其他扣除。
    pub cumulative_extra_deduction_cents: i64,
    /// 累计已预扣预缴税额。
    pub cumulative_tax_cents: i64,
    /// 截至这一期的任职受雇月份数（减除费用按它算）；系统按入职日期估一个默认值，可改。
    pub months_employed: u32,
    /// 怎么来的：`typed`（手工录入）或 `imported`（从文件导入）。
    pub source: String,
    pub note: String,
}

/// 一行封账快照（表 `pay_snapshot`，二期开发方案 3.1.10）。写进去之后 `document_json`、`result_json` 不再改，
/// 只往 `appendix_json` 里追加。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PaySnapshot {
    pub id: SnapshotId,
    pub period_id: PayPeriodId,
    pub employee_id: EmployeeId,
    /// 算这个人用到的全部输入（`snapshot::SnapshotDoc` 的 JSON 文本），自包含。
    pub document_json: String,
    /// 封账那一刻他的每一项金额（`PayLineResult` 的 JSON 文本）。
    pub result_json: String,
    /// 封账以后追加的记录（JSON 数组文本），只往里加；刚开始是 `[]`。
    pub appendix_json: String,
    /// 封账的时间和操作人。
    pub taken_at: String,
    pub taken_by: String,
}

/// 一段参保信息（表 `social_enrollment`，二期第 2 步开发方案 1.1）：一人一险种可有多段，段不重叠
/// （重叠由服务层按 [`crate::payroll::check_segments`] 的同样办法拦）。参保机构不按人维护（主会话定的简化）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SocialEnrollment {
    pub id: SocialEnrollmentId,
    pub employee_id: EmployeeId,
    /// 险种。
    pub kind: SocialKind,
    /// 参保状态：本单位缴 / 其他单位缴 / 不缴。
    pub status: EnrollStatus,
    /// 起始缴费月份，按缴费月份比（`YYYY-MM`）；起始月 ≤ 缴费月份就整月缴，不按天折算（0.2 第 10 条）。
    #[serde(with = "crate::pay_model::year_month")]
    pub start_month: YearMonth,
    /// 截止月份（含）；空表示一直有效（同 [`SalaryStandard`] 的写法）。
    #[serde(with = "crate::pay_model::optional_year_month")]
    pub end_month: Option<YearMonth>,
    /// 说明。
    pub note: String,
    /// 作废标记，不物理删除（红线 2）。
    pub voided: bool,
}

/// 一段缴费基数（表 `social_base`，二期第 2 步开发方案 1.1）：结构和 [`SocialEnrollment`] 同构，
/// 一人一险种可有多段，段不重叠（服务层拦）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SocialBase {
    pub id: SocialBaseId,
    pub employee_id: EmployeeId,
    /// 险种。
    pub kind: SocialKind,
    /// 该险种的月缴费基数，截断上下限**之前**的登记值，单位"分"，不能为负（红线 6）。
    pub base_cents: i64,
    /// 起始缴费月份（`YYYY-MM`）。
    #[serde(with = "crate::pay_model::year_month")]
    pub start_month: YearMonth,
    /// 截止月份（含）；空表示一直有效。
    #[serde(with = "crate::pay_model::optional_year_month")]
    pub end_month: Option<YearMonth>,
    /// 说明。
    pub note: String,
    /// 作废标记，不物理删除。
    pub voided: bool,
}

/// 一笔社保欠款（表 `social_arrears`，二期第 2 步开发方案 1.1）：记"产生"和**手工收回**（不从工资扣的
/// 收回，本人交现金、离职结算等）；通过工资的补扣仍然复用 `pay_adjustment`（自动补扣和手工登记的
/// 补扣欠款都是它的一种）。欠款是计算结果，所属月份封账后由触发器冻结（迁移 005）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SocialArrears {
    pub id: SocialArrearsId,
    pub employee_id: EmployeeId,
    /// 欠款产生（或收回登记）在哪个工资月份。
    pub period_id: PayPeriodId,
    /// 本笔的带符号金额，单位"分"：正数是产生的欠款（auto / manual），负数是手工收回
    /// （`source = manual`），不能为 0。
    pub amount_cents: i64,
    /// 怎么记下的：计算自动记 / 手工登记。自动记的重算时整批重写，不能单独作废；
    /// 手工行（正负都算）可以作废，作废一笔收回等于这笔欠款恢复未还。
    pub source: ArrearsSource,
    /// 原因，必填；自动记的写"YYYY-MM 社保个人部分工资不够扣"。
    pub reason: String,
    /// 登记错了可作废（打标记，不删除）；作废要原因。
    pub voided: bool,
    pub void_reason: String,
}

// ---------- 工资月份、税款所属期 ----------

/// 年月写成 `YYYY-MM`。年份补足四位，和 [`read_year_month`] 互为逆运算（[`YearMonth::display`] 不补零，那是给人看的）。
fn write_year_month(value: YearMonth) -> String {
    format!("{:04}-{:02}", value.year, value.month)
}

/// 只认 `YYYY-MM` 这一种写法。
fn read_year_month(text: &str) -> Option<YearMonth> {
    let bytes = text.as_bytes();
    let digits = |part: &[u8]| part.iter().all(u8::is_ascii_digit);
    if bytes.len() != 7 || bytes[4] != b'-' || !digits(&bytes[..4]) || !digits(&bytes[5..]) {
        return None;
    }
    let year = text[..4].parse::<i16>().ok()?;
    let month = text[5..].parse::<i8>().ok()?;
    YearMonth::new(year, month)
}

/// 只认程序自己写出的 `YYYY-MM-DD`：按导入用的宽松写法解析之后再写回去，要和原文一字不差——
/// 所以 `2027/3/15`、`2027-3-15` 都不算。
fn read_day(text: &str) -> Option<Date> {
    let Some(dates::ParsedDate::Day(day)) = dates::parse_date_text(text) else {
        return None;
    };
    (dates::format_day(day) == text).then_some(day)
}

// 下面四个是 PayMonth、TaxPeriod 和几个文本适配模块共用的小函数，年月的写法只此一处。

/// 读不出年月时的报错文字。
fn month_error<E: serde::de::Error>(text: &str) -> E {
    E::custom(format!("年月「{text}」认不出，应写成 2027-03 这样的形式"))
}

/// 读不出日期时的报错文字。
fn day_error<E: serde::de::Error>(text: &str) -> E {
    E::custom(format!(
        "日期「{text}」认不出，应写成 2027-03-15 这样的形式"
    ))
}

/// 年月写成 `YYYY-MM` 文本。
fn serialize_month<S: Serializer>(value: YearMonth, serializer: S) -> Result<S::Ok, S::Error> {
    serializer.serialize_str(&write_year_month(value))
}

/// 只认 `YYYY-MM` 文本；写成数字、别的写法都报错。
fn deserialize_month<'de, D: Deserializer<'de>>(deserializer: D) -> Result<YearMonth, D::Error> {
    let text = String::deserialize(deserializer)?;
    read_year_month(&text).ok_or_else(|| month_error(&text))
}

/// 工资月份：劳动对应的月份。和税款所属期 [`TaxPeriod`] 是两种东西，故意不共用一个类型。
///
/// 库里和 JSON 里写成 `YYYY-MM` 文本。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct PayMonth(pub YearMonth);

impl PayMonth {
    /// 月份不在 1 到 12 之间时返回 `None`。
    pub const fn new(year: i16, month: i8) -> Option<Self> {
        match YearMonth::new(year, month) {
            Some(year_month) => Some(Self(year_month)),
            None => None,
        }
    }

    /// 某一天所在的月。
    pub fn of(date: Date) -> Self {
        Self(YearMonth::of(date))
    }

    /// 只认 `YYYY-MM`。库里和快照里都是这个写法，认不出就是数据有问题，不接受别的写法
    /// （[`YearMonth::parse`] 连 `2027年3月`、`202703` 也认，那是给导入用的）。
    pub fn parse(text: &str) -> Option<Self> {
        read_year_month(text).map(Self)
    }

    /// 显示成 `2027-01`；写库也用它。
    pub fn display(self) -> String {
        write_year_month(self.0)
    }

    /// 这个月的 1 日；超出日期能表示的范围时为 `None`。
    pub fn first_day(self) -> Option<Date> {
        self.0.first_day()
    }

    /// 这个月的最后一天。
    pub fn last_day(self) -> Option<Date> {
        self.0.last_day()
    }

    /// 上一个月。
    pub fn previous(self) -> Option<Self> {
        self.0.previous().map(Self)
    }

    /// 下一个月；年份超出范围时为 `None`。
    pub fn next(self) -> Option<Self> {
        YearMonth::from_index(self.0.index() + 1).map(Self)
    }
}

impl Serialize for PayMonth {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serialize_month(self.0, serializer)
    }
}

impl<'de> Deserialize<'de> for PayMonth {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        deserialize_month(deserializer).map(Self)
    }
}

/// 税款所属期：这笔工资在个税申报里算哪个月，按发放日期归并到"年-月"。
///
/// 和工资月份 [`PayMonth`] 是两种东西，故意不共用一个类型：次月发放的单位，2027 年 1 月发的工资
/// 工资月份是 2026-12、税款所属期是 2027-01，个税年度按后者重新起算。库里和 JSON 里写成 `YYYY-MM` 文本。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct TaxPeriod(pub YearMonth);

impl TaxPeriod {
    /// 月份不在 1 到 12 之间时返回 `None`。
    pub const fn new(year: i16, month: i8) -> Option<Self> {
        match YearMonth::new(year, month) {
            Some(year_month) => Some(Self(year_month)),
            None => None,
        }
    }

    /// 某一天所在的税款所属期。
    pub fn of(date: Date) -> Self {
        Self(YearMonth::of(date))
    }

    /// 只认 `YYYY-MM`（同 [`PayMonth::parse`]）。
    pub fn parse(text: &str) -> Option<Self> {
        read_year_month(text).map(Self)
    }

    /// 显示成 `2027-01`；写库也用它。
    pub fn display(self) -> String {
        write_year_month(self.0)
    }

    /// 这个月的 1 日；超出日期能表示的范围时为 `None`。
    pub fn first_day(self) -> Option<Date> {
        self.0.first_day()
    }

    /// 这个月的最后一天。
    pub fn last_day(self) -> Option<Date> {
        self.0.last_day()
    }

    /// 上一期。
    pub fn previous(self) -> Option<Self> {
        self.0.previous().map(Self)
    }

    /// 下一期；年份超出范围时为 `None`。
    pub fn next(self) -> Option<Self> {
        YearMonth::from_index(self.0.index() + 1).map(Self)
    }

    /// 纳税年度 = 公历年份。
    pub const fn tax_year(self) -> i16 {
        self.0.year
    }

    /// 是不是这个纳税年度的第一个税款所属期（1 月）：累计数从这里重新起算。
    pub const fn is_first_of_year(self) -> bool {
        self.0.month == 1
    }
}

impl Serialize for TaxPeriod {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serialize_month(self.0, serializer)
    }
}

impl<'de> Deserialize<'de> for TaxPeriod {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        deserialize_month(deserializer).map(Self)
    }
}

/// 取值上没挂工资口径（`ItemAttrs.pay` 是 `None`，升级前存的属性都是这样）时，按状态编码给的默认口径
/// （二期开发方案 3.2、二期方案 6.3）：在岗 → 年薪制；待岗、内退 → 固定月金额；未入职、离职、退休 → 不进；
/// 认不出的编码 → 不进（不认识的状态不发钱，要发先挂上属性或登记薪酬标准）。
pub fn default_policy(status_code: &str) -> PayPolicy {
    match status_code {
        status::ON_DUTY => PayPolicy::Annual,
        status::STANDBY | status::EARLY_RETIRED => PayPolicy::Monthly,
        _ => PayPolicy::Excluded,
    }
}

// ---------- 日期、年月的文本形式 ----------
// 后面几个模块的快照结构里直接用到 Date、YearMonth 的字段，写 `#[serde(with = "crate::pay_model::year_month")]`
// 指到这里。jiff 的 serde 特性一期有意没开（根 Cargo.toml 不动），日期一律走文本；读的时候只认程序自己写出的
// 那一种写法，认不出来报错、不兜底——快照是程序自己写的，写坏了就是坏了。

/// `YearMonth` 字段写成 `YYYY-MM` 文本。
pub mod year_month {
    use super::deserialize_month;
    use crate::dates::YearMonth;
    use serde::{Deserializer, Serializer};

    /// 写成 `YYYY-MM`。
    pub fn serialize<S: Serializer>(value: &YearMonth, serializer: S) -> Result<S::Ok, S::Error> {
        super::serialize_month(*value, serializer)
    }

    /// 只认 `YYYY-MM`，别的写法报错。
    pub fn deserialize<'de, D: Deserializer<'de>>(deserializer: D) -> Result<YearMonth, D::Error> {
        deserialize_month(deserializer)
    }
}

/// `Option<YearMonth>` 字段写成 `YYYY-MM` 文本或 `null`。
pub mod optional_year_month {
    use super::{month_error, read_year_month, write_year_month};
    use crate::dates::YearMonth;
    use serde::{Deserialize, Deserializer, Serializer};

    /// 写成 `YYYY-MM`；没有值是 `null`。
    pub fn serialize<S: Serializer>(
        value: &Option<YearMonth>,
        serializer: S,
    ) -> Result<S::Ok, S::Error> {
        match value {
            Some(year_month) => serializer.serialize_some(&write_year_month(*year_month)),
            None => serializer.serialize_none(),
        }
    }

    /// 只认 `YYYY-MM` 或 `null`，别的写法报错。
    pub fn deserialize<'de, D: Deserializer<'de>>(
        deserializer: D,
    ) -> Result<Option<YearMonth>, D::Error> {
        let text = Option::<String>::deserialize(deserializer)?;
        text.map(|text| read_year_month(&text).ok_or_else(|| month_error(&text)))
            .transpose()
    }
}

/// `Date` 字段写成 `YYYY-MM-DD` 文本。
pub mod day {
    use super::{day_error, read_day};
    use crate::dates::format_day;
    use jiff::civil::Date;
    use serde::{Deserialize, Deserializer, Serializer};

    /// 写成 `YYYY-MM-DD`。
    pub fn serialize<S: Serializer>(value: &Date, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&format_day(*value))
    }

    /// 只认 `YYYY-MM-DD`，别的写法报错。
    pub fn deserialize<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Date, D::Error> {
        let text = String::deserialize(deserializer)?;
        read_day(&text).ok_or_else(|| day_error(&text))
    }
}

/// `Option<Date>` 字段写成 `YYYY-MM-DD` 文本或 `null`。
pub mod optional_day {
    use super::{day_error, read_day};
    use crate::dates::format_day;
    use jiff::civil::Date;
    use serde::{Deserialize, Deserializer, Serializer};

    /// 写成 `YYYY-MM-DD`；没有值是 `null`。
    pub fn serialize<S: Serializer>(
        value: &Option<Date>,
        serializer: S,
    ) -> Result<S::Ok, S::Error> {
        match value {
            Some(day) => serializer.serialize_some(&format_day(*day)),
            None => serializer.serialize_none(),
        }
    }

    /// 只认 `YYYY-MM-DD` 或 `null`，别的写法报错。
    pub fn deserialize<'de, D: Deserializer<'de>>(
        deserializer: D,
    ) -> Result<Option<Date>, D::Error> {
        let text = Option::<String>::deserialize(deserializer)?;
        text.map(|text| read_day(&text).ok_or_else(|| day_error(&text)))
            .transpose()
    }
}

/// `Option<(Date, Date)>` 字段（例如不足月的在职起止日）写成 `["2027-03-15","2027-03-31"]` 或 `null`。
pub mod day_range {
    use super::{day_error, read_day};
    use crate::dates::format_day;
    use jiff::civil::Date;
    use serde::{Deserialize, Deserializer, Serializer};

    /// 写成 `["起","止"]` 两个 `YYYY-MM-DD`；没有值是 `null`。
    pub fn serialize<S: Serializer>(
        value: &Option<(Date, Date)>,
        serializer: S,
    ) -> Result<S::Ok, S::Error> {
        match value {
            Some((from, to)) => serializer.serialize_some(&[format_day(*from), format_day(*to)]),
            None => serializer.serialize_none(),
        }
    }

    /// 只认两个 `YYYY-MM-DD` 组成的数组或 `null`，别的写法报错。
    pub fn deserialize<'de, D: Deserializer<'de>>(
        deserializer: D,
    ) -> Result<Option<(Date, Date)>, D::Error> {
        let text = Option::<(String, String)>::deserialize(deserializer)?;
        text.map(|(from, to)| {
            Ok((
                read_day(&from).ok_or_else(|| day_error(&from))?,
                read_day(&to).ok_or_else(|| day_error(&to))?,
            ))
        })
        .transpose()
    }
}

/// 二期工资模块里固定使用的编码。
pub mod codes {
    /// 二期开发方案 3.4 那 25 个预置工资项目的编码。预置清单（名称、属性、取整、导出列）在 `hr-app` 的
    /// `seed.rs`，那里的每一行都按这里的常量写。使用者后来加的项目不带这里的编码，见
    /// [`crate::model::codes::pay_item::CUSTOM_PREFIX`]。
    pub mod pay_item {
        /// 工号（文字，从档案带过来，不导出）。
        pub const EMPLOYEE_NO: &str = "employee_no";
        /// 姓名。
        pub const NAME: &str = "name";
        /// 部门名称。
        pub const DEPARTMENT: &str = "department";
        /// 身份证号。
        pub const ID_NUMBER: &str = "id_number";
        /// 年度薪酬（输入，来自薪酬标准）。
        pub const ANNUAL_SALARY: &str = "annual_salary";
        /// 固定工资（公式：年度薪酬 × 固定工资比例）。
        pub const FIXED_WAGE: &str = "fixed_wage";
        /// 预发绩效（公式：年度薪酬 × 预发比例）。
        pub const ADVANCE_PERFORMANCE: &str = "advance_performance";
        /// 固定发放额（公式：薪酬标准的月金额）。
        pub const FIXED_AMOUNT: &str = "fixed_amount";
        /// 考勤扣款（手工）。
        pub const ATTENDANCE_DEDUCTION: &str = "attendance_deduction";
        /// 驻村补贴（手工）。
        pub const VILLAGE_ALLOWANCE: &str = "village_allowance";
        /// 应发工资（小计）。
        pub const GROSS_PAY: &str = "gross_pay";
        /// 代扣养老。
        pub const SOCIAL_PENSION: &str = "social_pension";
        /// 代扣其他单位养老。
        pub const SOCIAL_PENSION_OTHER: &str = "social_pension_other";
        /// 代扣失业。
        pub const SOCIAL_UNEMPLOYMENT: &str = "social_unemployment";
        /// 代扣其他单位失业。
        pub const SOCIAL_UNEMPLOYMENT_OTHER: &str = "social_unemployment_other";
        /// 代扣医疗基本险（和大病医疗并成导出表的一列，排在前的那个）。
        pub const SOCIAL_MEDICAL: &str = "social_medical";
        /// 大病医疗（固定金额）。
        pub const SOCIAL_CRITICAL_ILLNESS: &str = "social_critical_illness";
        /// 代缴公积金。
        pub const SOCIAL_HPF: &str = "social_hpf";
        /// 代扣代缴社保公积金合计（小计）。
        pub const SOCIAL_TOTAL: &str = "social_total";
        /// 代扣个人所得税（公式）。
        pub const INCOME_TAX: &str = "income_tax";
        /// 扣款合计（小计）。
        pub const DEDUCTION_TOTAL: &str = "deduction_total";
        /// 税后工资（小计）。
        pub const AFTER_TAX: &str = "after_tax";
        /// 代扣工会经费（公式）。
        pub const UNION_FEE: &str = "union_fee";
        /// 实发工资（小计）。
        pub const NET_PAY: &str = "net_pay";
        /// 备注（文字，手工）。
        pub const REMARK: &str = "remark";

        /// 全部预置项目的编码，按预置的显示顺序（也就是 `sort_order` 的先后）。
        pub const PRESET: [&str; 25] = [
            EMPLOYEE_NO,
            NAME,
            DEPARTMENT,
            ID_NUMBER,
            ANNUAL_SALARY,
            FIXED_WAGE,
            ADVANCE_PERFORMANCE,
            FIXED_AMOUNT,
            ATTENDANCE_DEDUCTION,
            VILLAGE_ALLOWANCE,
            GROSS_PAY,
            SOCIAL_PENSION,
            SOCIAL_PENSION_OTHER,
            SOCIAL_UNEMPLOYMENT,
            SOCIAL_UNEMPLOYMENT_OTHER,
            SOCIAL_MEDICAL,
            SOCIAL_CRITICAL_ILLNESS,
            SOCIAL_HPF,
            SOCIAL_TOTAL,
            INCOME_TAX,
            DEDUCTION_TOTAL,
            AFTER_TAX,
            UNION_FEE,
            NET_PAY,
            REMARK,
        ];
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::codes as model_codes;
    use crate::model::codes::{audit, dict, entity};
    use crate::model::{ItemAttrs, RosterKind};
    use serde::de::DeserializeOwned;
    use serde_json::json;

    fn day(year: i16, month: i8, day: i8) -> Date {
        Date::new(year, month, day).expect("测试日期有效")
    }

    fn ym(year: i16, month: i8) -> YearMonth {
        YearMonth::new(year, month).expect("测试月份有效")
    }

    fn pay(year: i16, month: i8) -> PayMonth {
        PayMonth(ym(year, month))
    }

    fn tax(year: i16, month: i8) -> TaxPeriod {
        TaxPeriod(ym(year, month))
    }

    /// 一个枚举的全部取值和它的读法，让"每个值往返"的检查对每个枚举跑同一遍。
    trait StoredText: Copy + PartialEq + std::fmt::Debug + Serialize + 'static {
        /// 全部取值和各自的存库文字（二期开发方案 3.1、3.8 和领域分册表 1.1 列的写法）。
        const VALUES: &'static [(Self, &'static str)];
        /// 对外公开的 `ALL`。
        const PUBLIC_ALL: &'static [Self];
        fn as_str(self) -> &'static str;
        /// 读库的读法：有兜底值的枚举走 `parse`，没有的（公式槽、名目）走 `from_text`；读不出是 `None`。
        fn parse(text: &str) -> Option<Self>;
        fn from_text(text: &str) -> Option<Self>;
        fn label(self) -> &'static str;
    }

    // $parse 是"读库的读法包一层 Option"：有兜底值的枚举传 parse，没有兜底值的（公式槽、名目）传 from_text。
    macro_rules! stored_text_for {
        ($ty:ty, $all:expr, [$($value:expr => $text:literal),* $(,)?], $parse:expr) => {
            impl StoredText for $ty {
                const VALUES: &'static [(Self, &'static str)] = &[$(($value, $text)),*];
                const PUBLIC_ALL: &'static [Self] = $all;
                fn as_str(self) -> &'static str {
                    <$ty>::as_str(self)
                }
                fn parse(text: &str) -> Option<Self> {
                    $parse(text)
                }
                fn from_text(text: &str) -> Option<Self> {
                    <$ty>::from_text(text)
                }
                fn label(self) -> &'static str {
                    <$ty>::label(self)
                }
            }
        };
    }

    /// 一期的 `ItemStatus` 没有 `from_text`，手写一份同样的检查（它有两个值）。
    macro_rules! stored_text_for_status {
        ($all:expr, [$($value:expr => $text:literal),* $(,)?]) => {
            impl StoredText for ItemStatus {
                const VALUES: &'static [(Self, &'static str)] = &[$(($value, $text)),*];
                const PUBLIC_ALL: &'static [Self] = $all;
                fn as_str(self) -> &'static str {
                    ItemStatus::as_str(self)
                }
                fn parse(text: &str) -> Option<Self> {
                    Some(ItemStatus::parse(text))
                }
                fn from_text(text: &str) -> Option<Self> {
                    Self::VALUES
                        .iter()
                        .find(|(value, _)| value.as_str() == text)
                        .map(|(value, _)| *value)
                }
                fn label(self) -> &'static str {
                    ItemStatus::label(self)
                }
            }
        };
    }

    stored_text_for!(PayItemKind, &PayItemKind::ALL, [
        PayItemKind::Input => "input", PayItemKind::Earning => "earning",
        PayItemKind::Deduction => "deduction", PayItemKind::Subtotal => "subtotal",
        PayItemKind::Text => "text",
    ], |text| Some(PayItemKind::parse(text)));
    stored_text_for!(PaySource, &PaySource::ALL, [
        PaySource::Employee => "employee", PaySource::Standard => "standard",
        PaySource::Manual => "manual", PaySource::Formula => "formula",
    ], |text| Some(PaySource::parse(text)));
    stored_text_for!(PayFormula, &PayFormula::ALL, [
        PayFormula::FixedFromAnnual => "fixed_from_annual",
        PayFormula::AdvanceFromAnnual => "advance_from_annual",
        PayFormula::StandardAmount => "standard_amount", PayFormula::Gross => "gross",
        PayFormula::SocialPension => "social_pension",
        PayFormula::SocialUnemployment => "social_unemployment",
        PayFormula::SocialMedical => "social_medical",
        PayFormula::SocialCriticalIllness => "social_critical_illness",
        PayFormula::SocialHpf => "social_hpf",
        PayFormula::SocialTotal => "social_total", PayFormula::IncomeTax => "income_tax",
        PayFormula::DeductionTotal => "deduction_total", PayFormula::AfterTax => "after_tax",
        PayFormula::UnionFee => "union_fee", PayFormula::NetPay => "net_pay",
    ], PayFormula::from_text);
    stored_text_for!(SocialKind, &SocialKind::ALL, [
        SocialKind::Pension => "pension", SocialKind::Medical => "medical",
        SocialKind::Unemployment => "unemployment", SocialKind::Maternity => "maternity",
        SocialKind::Injury => "injury", SocialKind::Hpf => "hpf",
    ], SocialKind::from_text);
    stored_text_for!(EnrollStatus, &EnrollStatus::ALL, [
        EnrollStatus::Own => "own", EnrollStatus::OtherUnit => "other_unit",
        EnrollStatus::None => "none",
    ], EnrollStatus::from_text);
    stored_text_for!(ArrearsSource, &ArrearsSource::ALL, [
        ArrearsSource::Auto => "auto", ArrearsSource::Manual => "manual",
    ], |text| Some(ArrearsSource::parse(text)));
    stored_text_for!(TaxAttribute, &TaxAttribute::ALL, [
        TaxAttribute::None => "none", TaxAttribute::Taxable => "taxable",
        TaxAttribute::PreTaxInsurance => "pre_tax_insurance",
        TaxAttribute::OtherDeduction => "other_deduction",
    ], |text| Some(TaxAttribute::parse(text)));
    stored_text_for!(RoundMethod, &RoundMethod::ALL, [
        RoundMethod::HalfUp => "half_up", RoundMethod::Floor => "floor", RoundMethod::Ceil => "ceil",
    ], |text| Some(RoundMethod::parse(text)));
    stored_text_for!(Rounding, &Rounding::ALL, [
        Rounding::Cent => "cent",
        Rounding::Yuan(RoundMethod::HalfUp) => "yuan:half_up",
        Rounding::Yuan(RoundMethod::Floor) => "yuan:floor",
        Rounding::Yuan(RoundMethod::Ceil) => "yuan:ceil",
        Rounding::TenYuan(RoundMethod::HalfUp) => "ten_yuan:half_up",
        Rounding::TenYuan(RoundMethod::Floor) => "ten_yuan:floor",
        Rounding::TenYuan(RoundMethod::Ceil) => "ten_yuan:ceil",
    ], |text| Some(Rounding::parse(text)));
    stored_text_for!(PayMethod, &PayMethod::ALL, [
        PayMethod::Annual => "annual", PayMethod::Monthly => "monthly",
    ], |text| Some(PayMethod::parse(text)));
    stored_text_for!(PayPolicy, &PayPolicy::ALL, [
        PayPolicy::Annual => "annual", PayPolicy::Monthly => "monthly",
        PayPolicy::Excluded => "excluded",
    ], |text| Some(PayPolicy::parse(text)));
    stored_text_for!(StandardSource, &StandardSource::ALL, [
        StandardSource::Manual => "manual", StandardSource::EarlyRetirement => "early_retirement",
    ], |text| Some(StandardSource::parse(text)));
    stored_text_for!(PeriodStatus, &PeriodStatus::ALL, [
        PeriodStatus::Open => "open", PeriodStatus::Closed => "closed", PeriodStatus::Voided => "voided",
    ], |text| Some(PeriodStatus::parse(text)));
    stored_text_for!(JoinSource, &JoinSource::ALL, [
        JoinSource::Rule => "rule", JoinSource::Manual => "manual",
    ], |text| Some(JoinSource::parse(text)));
    stored_text_for!(EntryOrigin, &EntryOrigin::ALL, [
        EntryOrigin::Manual => "manual", EntryOrigin::Calculated => "calculated",
        EntryOrigin::Override => "override",
    ], |text| Some(EntryOrigin::parse(text)));
    stored_text_for!(AdjustmentKind, &AdjustmentKind::ALL, [
        AdjustmentKind::OneOff => "one_off", AdjustmentKind::BackPay => "back_pay",
        AdjustmentKind::BackDeduct => "back_deduct", AdjustmentKind::TaxDifference => "tax_difference",
    ], |text| Some(AdjustmentKind::parse(text)));
    stored_text_for!(TaxMethod, &TaxMethod::ALL, [
        TaxMethod::Merged => "merged", TaxMethod::Separate => "separate", TaxMethod::None => "none",
    ], |text| Some(TaxMethod::parse(text)));
    stored_text_for!(NoTaxCategory, &NoTaxCategory::ALL, [
        NoTaxCategory::Reissue => "reissue", NoTaxCategory::RefundTax => "refund_tax",
        NoTaxCategory::CollectTax => "collect_tax", NoTaxCategory::Arrears => "arrears",
    ], NoTaxCategory::from_text);
    stored_text_for_status!(&[ItemStatus::Active, ItemStatus::Inactive], [
        ItemStatus::Active => "active", ItemStatus::Inactive => "inactive",
    ]);

    #[test]
    fn enums_round_trip_through_their_stored_text() {
        fn check<T: StoredText>(name: &str) {
            let texts: Vec<&str> = T::VALUES.iter().map(|(_, text)| *text).collect();
            let mut distinct = texts.clone();
            distinct.sort_unstable();
            distinct.dedup();
            assert_eq!(distinct.len(), texts.len(), "{name}：存库文字不能重复");
            let public_texts: Vec<&str> =
                T::PUBLIC_ALL.iter().map(|value| value.as_str()).collect();
            assert_eq!(
                public_texts, texts,
                "{name}：公开的 ALL 和这里列的取值、顺序要一样"
            );
            for (value, text) in T::VALUES {
                assert_eq!(value.as_str(), *text, "{name}：存库文字");
                assert_eq!(
                    T::parse(text),
                    Some(*value),
                    "{name}：读库的读法要认得 {text}"
                );
                assert_eq!(
                    T::from_text(text),
                    Some(*value),
                    "{name}：from_text({text})"
                );
                assert_eq!(
                    serde_json::to_value(value).unwrap(),
                    json!(text),
                    "{name}：JSON 里写成存库文字"
                );
                assert!(!value.label().is_empty(), "{name}：界面名称不能是空的");
                assert_eq!(
                    T::from_text("bogus"),
                    None,
                    "{name}：from_text 认不出来不兜底"
                );
            }
        }
        check::<PayItemKind>("工资项目类别");
        check::<PaySource>("数值来源");
        check::<PayFormula>("公式槽");
        check::<SocialKind>("社保险种");
        check::<EnrollStatus>("参保状态");
        check::<ArrearsSource>("欠款的来源");
        check::<TaxAttribute>("计税属性");
        check::<RoundMethod>("取整方法");
        check::<Rounding>("取整方式");
        check::<PayMethod>("发法");
        check::<PayPolicy>("工资口径");
        check::<StandardSource>("薪酬标准的来源");
        check::<PeriodStatus>("工资月份的状态");
        check::<JoinSource>("怎么进的名单");
        check::<EntryOrigin>("金额的来源");
        check::<AdjustmentKind>("补差的种类");
        check::<TaxMethod>("计税方式");
        check::<NoTaxCategory>("不计税的名目");
        check::<ItemStatus>("启用状态");
    }

    #[test]
    fn unknown_stored_text_falls_back_as_specified() {
        assert_eq!(
            PayItemKind::parse("bogus"),
            PayItemKind::Input,
            "不进任何合计，最不容易算错钱"
        );
        assert_eq!(
            PaySource::parse("bogus"),
            PaySource::Manual,
            "库里这一列的默认值"
        );
        assert_eq!(
            TaxAttribute::parse("bogus"),
            TaxAttribute::None,
            "库里这一列的默认值"
        );
        assert_eq!(Rounding::parse("bogus"), Rounding::Cent, "到分等于不取整");
        assert_eq!(
            ItemStatus::parse("bogus"),
            ItemStatus::Inactive,
            "一期已有的写法"
        );
        assert_eq!(
            PayMethod::parse("bogus"),
            PayMethod::Annual,
            "算不出来会进 problems，不会悄悄算错"
        );
        assert_eq!(
            PayPolicy::parse("bogus"),
            PayPolicy::Excluded,
            "不认识的状态不进工资表"
        );
        assert_eq!(
            StandardSource::parse("bogus"),
            StandardSource::Manual,
            "库里这一列的默认值"
        );
        assert_eq!(
            PeriodStatus::parse("bogus"),
            PeriodStatus::Closed,
            "认不出的状态宁可拦住修改"
        );
        assert_eq!(
            JoinSource::parse("bogus"),
            JoinSource::Rule,
            "库里这一列的默认值"
        );
        assert_eq!(
            EntryOrigin::parse("bogus"),
            EntryOrigin::Manual,
            "库里这一列的默认值"
        );
        assert_eq!(
            AdjustmentKind::parse("bogus"),
            AdjustmentKind::OneOff,
            "一次性发放对金额的符号没有要求"
        );
        assert_eq!(
            TaxMethod::parse("bogus"),
            TaxMethod::Merged,
            "认不出时宁可多计收入"
        );
        // 没有兜底值的几个：认不出来就是"没有"
        assert_eq!(NoTaxCategory::from_text("bogus"), None, "没有名目");
        assert_eq!(PayFormula::from_text("bogus"), None, "没有公式");
        assert_eq!(NoTaxCategory::from_text(""), None, "库里的空串表示没有名目");
        assert_eq!(PayFormula::from_text(""), None, "库里的空串表示没有公式");
        // 险种、参保状态认不出也不兜底：算错一个状态就是多扣或漏扣
        assert_eq!(SocialKind::from_text("bogus"), None, "没有这个险种");
        assert_eq!(EnrollStatus::from_text("bogus"), None, "没有这个状态");
    }

    #[test]
    fn required_and_social_slots_partition_all_formulas() {
        // 十个必需槽加五个社保槽恰好是全部 15 个槽，两两不重；社保槽是可选的，
        // 整月检查只要求 REQUIRED 里的十个（旧快照里 K～P 还是手工项）
        let mut every = PayFormula::REQUIRED.to_vec();
        every.extend_from_slice(&PayFormula::SOCIAL_SLOTS);
        let mut sorted = every.clone();
        sorted.sort_by_key(|formula| formula.as_str());
        sorted.dedup();
        assert_eq!(
            sorted.len(),
            PayFormula::ALL.len(),
            "必需槽加社保槽不重不漏"
        );
        assert_eq!(PayFormula::ALL.len(), 15);
        let mut with_slots = every;
        with_slots.sort_by_key(|formula| formula.as_str());
        let mut all_sorted: Vec<PayFormula> = PayFormula::ALL.to_vec();
        all_sorted.sort_by_key(|formula| formula.as_str());
        assert_eq!(with_slots, all_sorted, "社保槽都在 ALL 里");
        // 大病槽不算"个人要缴的险种"那一栏的事：险种层工伤、生育个人不缴
        assert!(!SocialKind::Injury.paid_by_person());
        assert!(!SocialKind::Maternity.paid_by_person());
        for kind in [
            SocialKind::Pension,
            SocialKind::Medical,
            SocialKind::Unemployment,
            SocialKind::Hpf,
        ] {
            assert!(kind.paid_by_person(), "{}", kind.label());
        }
    }

    #[test]
    fn pay_month_parses_only_year_dash_month() {
        assert_eq!(PayMonth::parse("2027-03"), Some(pay(2027, 3)));
        for text in ["2027-3", "2027年3月", "202703", "2027-03-01", ""] {
            assert_eq!(PayMonth::parse(text), None, "「{text}」不是 YYYY-MM");
        }
        // 显示和解析互为逆运算，全年十二个月都走得通
        for month in 1..=12 {
            let value = pay(2027, month);
            assert_eq!(PayMonth::parse(&value.display()), Some(value));
        }
        assert_eq!(pay(999, 1).display(), "0999-01", "年份补足四位");
        assert_eq!(PayMonth::parse("0999-01"), Some(pay(999, 1)));
    }

    #[test]
    fn pay_month_knows_its_days_and_neighbours() {
        assert_eq!(PayMonth::new(2027, 13), None);
        assert_eq!(PayMonth::new(2027, 0), None);
        let march = pay(2027, 3);
        assert_eq!(march.first_day(), Some(day(2027, 3, 1)));
        assert_eq!(march.last_day(), Some(day(2027, 3, 31)));
        assert_eq!(march.display(), "2027-03");
        assert_eq!(pay(2027, 2).last_day(), Some(day(2027, 2, 28)));
        assert_eq!(pay(2028, 2).last_day(), Some(day(2028, 2, 29)), "闰年");
        assert_eq!(pay(2027, 1).previous(), Some(pay(2026, 12)));
        assert_eq!(pay(2026, 12).next(), Some(pay(2027, 1)));
        assert_eq!(pay(i16::MAX, 12).next(), None, "年份超出范围");
    }

    #[test]
    fn pay_month_orders_across_years() {
        assert!(pay(2026, 12) < pay(2027, 1));
        assert_eq!(PayMonth::of(day(2027, 3, 15)), pay(2027, 3));
    }

    #[test]
    fn tax_period_knows_its_year_and_first_period() {
        assert_eq!(tax(2027, 3).tax_year(), 2027);
        assert!(tax(2027, 1).is_first_of_year());
        assert!(!tax(2027, 12).is_first_of_year());
        assert!(!tax(2026, 12).is_first_of_year());
    }

    #[test]
    fn tax_period_has_the_same_calendar_tools_as_pay_month() {
        assert_eq!(TaxPeriod::new(2027, 13), None);
        assert_eq!(TaxPeriod::parse("2026-12"), Some(tax(2026, 12)));
        assert_eq!(TaxPeriod::parse("2026-12-01"), None);
        assert_eq!(tax(2026, 12).display(), "2026-12");
        assert_eq!(tax(2026, 12).next(), Some(tax(2027, 1)), "跨年");
        assert_eq!(tax(2027, 1).previous(), Some(tax(2026, 12)));
        assert_eq!(tax(2027, 1).first_day(), Some(day(2027, 1, 1)));
        assert_eq!(tax(2027, 2).last_day(), Some(day(2027, 2, 28)));
        assert_eq!(tax(2028, 2).last_day(), Some(day(2028, 2, 29)), "闰年");
        // 1 月发放的 12 月工资：税款所属期是 1 月，纳税年度跟着它走
        assert_eq!(TaxPeriod::of(day(2027, 1, 5)), tax(2027, 1));
        assert!(tax(2027, 1) < tax(2027, 2));
    }

    #[test]
    fn default_policy_follows_the_status_codes() {
        assert_eq!(default_policy("on_duty"), PayPolicy::Annual);
        assert_eq!(default_policy("standby"), PayPolicy::Monthly);
        assert_eq!(default_policy("early_retired"), PayPolicy::Monthly);
        assert_eq!(default_policy("not_joined"), PayPolicy::Excluded);
        assert_eq!(default_policy("left"), PayPolicy::Excluded);
        assert_eq!(default_policy("retired"), PayPolicy::Excluded);
        assert_eq!(
            default_policy("something_new"),
            PayPolicy::Excluded,
            "认不出的编码不进工资表"
        );
    }

    #[test]
    fn old_attribute_json_without_pay_reads_as_none() {
        // 升级前存下的属性 JSON 没有 pay 这一项
        let attrs: ItemAttrs =
            serde_json::from_str(r#"{"counts_as_active":true,"roster":"active"}"#).unwrap();
        assert_eq!(
            attrs,
            ItemAttrs {
                counts_as_active: Some(true),
                roster: Some(RosterKind::Active),
                pay: None,
            }
        );
        let attrs: ItemAttrs = serde_json::from_str(r#"{"pay":"monthly"}"#).unwrap();
        assert_eq!(attrs.pay, Some(PayPolicy::Monthly));
        // 新写出去的带着这一项，读回来一样，存过值的不会丢
        let stored = ItemAttrs {
            pay: Some(PayPolicy::Excluded),
            ..ItemAttrs::default()
        };
        let text = serde_json::to_string(&stored).unwrap();
        assert!(text.contains(r#""pay":"excluded""#), "{text}");
        assert_eq!(serde_json::from_str::<ItemAttrs>(&text).unwrap(), stored);
    }

    #[test]
    fn snapshot_types_round_trip() {
        assert_eq!(
            serde_json::to_string(&pay(2027, 3)).unwrap(),
            r#""2027-03""#
        );
        assert_eq!(
            serde_json::to_string(&tax(2027, 3)).unwrap(),
            r#""2027-03""#
        );
        assert_eq!(serde_json::to_string(&EmployeeId(5)).unwrap(), "5");
        assert_eq!(
            serde_json::to_string(&Rounding::Yuan(RoundMethod::HalfUp)).unwrap(),
            r#""yuan:half_up""#
        );
        // 读回来相等
        assert_eq!(
            serde_json::from_str::<PayMonth>(r#""2027-03""#).unwrap(),
            pay(2027, 3)
        );
        assert_eq!(
            serde_json::from_str::<TaxPeriod>(r#""2027-03""#).unwrap(),
            tax(2027, 3)
        );
        assert_eq!(
            serde_json::from_str::<EmployeeId>("5").unwrap(),
            EmployeeId(5)
        );
        assert_eq!(
            serde_json::from_str::<Rounding>(r#""yuan:half_up""#).unwrap(),
            Rounding::Yuan(RoundMethod::HalfUp)
        );
        // 二期的十个编号类型同一期的 EmployeeId 一样是整数
        assert_eq!(serde_json::to_string(&PayMemberId(12)).unwrap(), "12");
        assert_eq!(
            serde_json::from_str::<SnapshotId>("7").unwrap(),
            SnapshotId(7)
        );
        assert_eq!(serde_json::to_string(&PayItemId(0)).unwrap(), "0");
        // 认不出的文字报错，不兜底（和读库用的 parse 不是一回事）
        assert!(serde_json::from_str::<Rounding>(r#""bogus""#).is_err());
        assert!(serde_json::from_str::<PayMonth>(r#""2027年3月""#).is_err());
        assert!(serde_json::from_str::<PayMonth>(r#""2027-3""#).is_err());
        assert!(
            serde_json::from_str::<TaxPeriod>("202703").is_err(),
            "数字也不是年月文本"
        );
    }

    #[test]
    fn rounding_knows_its_unit_and_method() {
        assert_eq!(
            (Rounding::Cent.unit_cents(), Rounding::Cent.method()),
            (1, RoundMethod::HalfUp)
        );
        let yuan_floor = Rounding::Yuan(RoundMethod::Floor);
        assert_eq!(
            (yuan_floor.unit_cents(), yuan_floor.method()),
            (100, RoundMethod::Floor)
        );
        let ten_yuan_ceil = Rounding::TenYuan(RoundMethod::Ceil);
        assert_eq!(
            (ten_yuan_ceil.unit_cents(), ten_yuan_ceil.method()),
            (1000, RoundMethod::Ceil)
        );
    }

    #[test]
    fn custom_prefix_starts_no_preset_item_code() {
        assert_eq!(model_codes::pay_item::CUSTOM_PREFIX, "custom_");
        let mut distinct = codes::pay_item::PRESET.to_vec();
        distinct.sort_unstable();
        distinct.dedup();
        assert_eq!(
            distinct.len(),
            codes::pay_item::PRESET.len(),
            "预置编码不能重复"
        );
        for code in codes::pay_item::PRESET {
            assert!(
                !code.starts_with(model_codes::pay_item::CUSTOM_PREFIX),
                "预置编码 {code} 不能带新增项目的前缀"
            );
        }
        // 清单和二期开发方案 3.4 那张表逐行对（顺序就是 sort_order）
        assert_eq!(
            codes::pay_item::PRESET,
            [
                "employee_no",
                "name",
                "department",
                "id_number",
                "annual_salary",
                "fixed_wage",
                "advance_performance",
                "fixed_amount",
                "attendance_deduction",
                "village_allowance",
                "gross_pay",
                "social_pension",
                "social_pension_other",
                "social_unemployment",
                "social_unemployment_other",
                "social_medical",
                "social_critical_illness",
                "social_hpf",
                "social_total",
                "income_tax",
                "deduction_total",
                "after_tax",
                "union_fee",
                "net_pay",
                "remark",
            ]
        );
    }

    #[test]
    fn shared_code_constants_match_the_contract() {
        assert_eq!(
            (
                dict::PAY_ITEM_CATEGORY,
                dict::DEDUCTION_KIND,
                dict::PAY_OFF_REASON
            ),
            ("pay_item_category", "deduction_kind", "pay_off_reason")
        );
        assert_eq!(
            (
                audit::CALCULATE,
                audit::CLOSE_PERIOD,
                audit::TAX_CHECK,
                audit::ADJUST,
                audit::REPLAY
            ),
            ("calculate", "close_period", "tax_check", "adjust", "replay")
        );
        assert_eq!(
            [
                entity::PAY_PERIOD,
                entity::PAY_MEMBER,
                entity::PAY_ENTRY,
                entity::PAY_ITEM,
                entity::PAY_RULE,
                entity::SALARY_STANDARD,
                entity::PAY_ADJUSTMENT,
                entity::TAX_DEDUCTION,
                entity::TAX_OPENING,
                entity::PAY_SNAPSHOT,
            ],
            [
                "pay_period",
                "pay_member",
                "pay_entry",
                "pay_item",
                "pay_rule",
                "salary_standard",
                "pay_adjustment",
                "tax_deduction",
                "tax_opening",
                "pay_snapshot",
            ]
        );
        // 二期第 2 步的三张社保表（对象种类和表名相同）
        assert_eq!(
            [
                entity::SOCIAL_ENROLLMENT,
                entity::SOCIAL_BASE,
                entity::SOCIAL_ARREARS,
            ],
            ["social_enrollment", "social_base", "social_arrears"]
        );
    }

    /// 社保三张表的记录也能在 JSON 里往返（快照的 `EmployeePayInput.social` 是另一个结构，
    /// 但年月的文本写法是同一套）。
    #[test]
    fn social_structs_round_trip_through_json() {
        let enrollment = SocialEnrollment {
            id: SocialEnrollmentId(3),
            employee_id: EmployeeId(2),
            kind: SocialKind::Pension,
            status: EnrollStatus::Own,
            start_month: ym(2026, 1),
            end_month: Some(ym(2026, 12)),
            note: "编造的参保段".to_string(),
            voided: false,
        };
        let text = serde_json::to_string(&enrollment).unwrap();
        for part in [
            r#""kind":"pension""#,
            r#""status":"own""#,
            r#""start_month":"2026-01""#,
            r#""end_month":"2026-12""#,
        ] {
            assert!(text.contains(part), "缺 {part}，实际是 {text}");
        }
        assert_eq!(
            serde_json::from_str::<SocialEnrollment>(&text).unwrap(),
            enrollment
        );
        // 截止月份没填读回来是没有
        let open_ended = SocialEnrollment {
            end_month: None,
            kind: SocialKind::Hpf,
            status: EnrollStatus::OtherUnit,
            ..enrollment
        };
        let text = serde_json::to_string(&open_ended).unwrap();
        assert!(text.contains(r#""end_month":null"#), "{text}");
        assert_eq!(
            serde_json::from_str::<SocialEnrollment>(&text).unwrap(),
            open_ended
        );

        let base = SocialBase {
            id: SocialBaseId(5),
            employee_id: EmployeeId(2),
            kind: SocialKind::Medical,
            base_cents: 440_300,
            start_month: ym(2026, 9),
            end_month: None,
            note: String::new(),
            voided: false,
        };
        let text = serde_json::to_string(&base).unwrap();
        assert!(text.contains(r#""base_cents":440300"#), "{text}");
        assert_eq!(serde_json::from_str::<SocialBase>(&text).unwrap(), base);

        let arrears = SocialArrears {
            id: SocialArrearsId(9),
            employee_id: EmployeeId(4),
            period_id: PayPeriodId(1),
            amount_cents: 67_451,
            source: ArrearsSource::Auto,
            reason: "2027-03 社保个人部分工资不够扣".to_string(),
            voided: false,
            void_reason: String::new(),
        };
        let text = serde_json::to_string(&arrears).unwrap();
        assert!(text.contains(r#""source":"auto""#), "{text}");
        assert_eq!(
            serde_json::from_str::<SocialArrears>(&text).unwrap(),
            arrears
        );
        // 手工登记的读回来一样
        let manual = SocialArrears {
            source: ArrearsSource::Manual,
            voided: true,
            void_reason: "登记错了".to_string(),
            ..arrears
        };
        let text = serde_json::to_string(&manual).unwrap();
        assert_eq!(
            serde_json::from_str::<SocialArrears>(&text).unwrap(),
            manual
        );
    }

    /// 编造的一条工资项目：考勤扣款。
    fn item() -> PayItem {
        PayItem {
            id: PayItemId(9),
            code: codes::pay_item::ATTENDANCE_DEDUCTION.to_string(),
            name: "考勤扣款".to_string(),
            kind: PayItemKind::Deduction,
            source: PaySource::Manual,
            formula: None,
            in_gross: true,
            in_social_total: false,
            tax_attribute: TaxAttribute::None,
            in_union_base: false,
            rounding: Rounding::Cent,
            export_column: "H".to_string(),
            export_header: String::new(),
            sort_order: 8,
            status: ItemStatus::Active,
            builtin: true,
            note: String::new(),
        }
    }

    #[test]
    fn check_item_attrs_refuses_a_deduction_in_both_totals() {
        let mut deduction = item();
        assert_eq!(check_item_attrs(&deduction), Ok(()));
        deduction.in_social_total = true;
        let error = check_item_attrs(&deduction).expect_err("扣款项同时计入两处要拦住");
        assert_eq!(error.field, Some("in_social_total"));
        assert!(
            error.message.contains("考勤扣款") && error.message.contains("计入社保合计"),
            "{}",
            error.message
        );
        // 只勾"计入社保合计"的扣款项、两个都勾的发放项都不受这一条限制
        deduction.in_gross = false;
        assert_eq!(check_item_attrs(&deduction), Ok(()));
        let mut earning = item();
        earning.kind = PayItemKind::Earning;
        earning.in_social_total = true;
        assert_eq!(check_item_attrs(&earning), Ok(()));
    }

    /// 编造的一段薪酬标准；截止月份由调用方给。
    fn standard(effective_to: Option<YearMonth>) -> SalaryStandard {
        SalaryStandard {
            id: SalaryStandardId(7),
            employee_id: EmployeeId(2),
            method: PayMethod::Annual,
            effective_from: ym(2027, 1),
            effective_to,
            amount_cents: 36_000_000,
            source: StandardSource::EarlyRetirement,
            note: String::new(),
            voided: false,
        }
    }

    #[test]
    fn structs_round_trip_through_json() {
        fn check<T>(name: &str, value: T, json_has: &[&str])
        where
            T: Serialize + DeserializeOwned + PartialEq + std::fmt::Debug,
        {
            let text = serde_json::to_string(&value).unwrap();
            for part in json_has {
                assert!(
                    text.contains(part),
                    "{name}：JSON 里要有 {part}，实际是 {text}"
                );
            }
            assert_eq!(
                serde_json::from_str::<T>(&text).unwrap(),
                value,
                "{name}：读回来要相等"
            );
        }
        // 编造的一条记录，各带齐每一种字段：年月、可空年月、日期、可空日期、带数据的枚举
        check(
            "PayItem",
            PayItem {
                formula: Some(PayFormula::Gross),
                rounding: Rounding::TenYuan(RoundMethod::Floor),
                ..item()
            },
            &[
                r#""id":9"#,
                r#""kind":"deduction""#,
                r#""formula":"gross""#,
                r#""rounding":"ten_yuan:floor""#,
                r#""status":"active""#,
            ],
        );
        check(
            "PayRule",
            PayRule {
                id: PayRuleId(4),
                rule_key: "pay.fixed_ratio".to_string(),
                effective_from: ym(2027, 1),
                value_text: "0.40".to_string(),
                note: "编造的测试值".to_string(),
                voided: false,
            },
            &[r#""effective_from":"2027-01""#, r#""value_text":"0.40""#],
        );
        check(
            "SalaryStandard",
            standard(Some(ym(2027, 12))),
            &[
                r#""effective_from":"2027-01""#,
                r#""effective_to":"2027-12""#,
                r#""amount_cents":36000000"#,
                r#""source":"early_retirement""#,
            ],
        );
        check(
            "SalaryStandard 一直有效",
            standard(None),
            &[r#""effective_to":null"#],
        );
        check(
            "PayPeriod",
            PayPeriod {
                id: PayPeriodId(1),
                month: pay(2027, 1),
                planned_pay_date: day(2027, 2, 5),
                actual_pay_date: None,
                tax_period: tax(2027, 2),
                status: PeriodStatus::Closed,
                void_reason: String::new(),
                voided_at: String::new(),
                voided_by: String::new(),
                calculated_at: Some("2027-02-03 10:20:30".to_string()),
                calculated_by: "测试操作人".to_string(),
                rule_versions_json: "{}".to_string(),
                closed_at: "2027-02-05 09:00:00".to_string(),
                closed_by: "测试操作人".to_string(),
                close_note: String::new(),
            },
            &[
                r#""month":"2027-01""#,
                r#""planned_pay_date":"2027-02-05""#,
                r#""actual_pay_date":null"#,
                r#""tax_period":"2027-02""#,
                r#""status":"closed""#,
            ],
        );
        check(
            "PayPeriod 更正过发放日期",
            PayPeriod {
                actual_pay_date: Some(day(2027, 2, 10)),
                ..PayPeriod {
                    id: PayPeriodId(1),
                    month: pay(2027, 1),
                    planned_pay_date: day(2027, 2, 5),
                    actual_pay_date: None,
                    tax_period: tax(2027, 2),
                    status: PeriodStatus::Closed,
                    void_reason: String::new(),
                    voided_at: String::new(),
                    voided_by: String::new(),
                    calculated_at: None,
                    calculated_by: String::new(),
                    rule_versions_json: "{}".to_string(),
                    closed_at: "2027-02-05 09:00:00".to_string(),
                    closed_by: "测试操作人".to_string(),
                    close_note: String::new(),
                }
            },
            &[
                r#""actual_pay_date":"2027-02-10""#,
                r#""calculated_at":null"#,
            ],
        );
        check(
            "PayMember",
            PayMember {
                id: PayMemberId(12),
                period_id: PayPeriodId(1),
                employee_id: EmployeeId(2),
                pay_method: PayMethod::Annual,
                included: true,
                off_reason: String::new(),
                off_note: String::new(),
                joined_by: JoinSource::Rule,
                active: true,
                department_id: Some(DepartmentId(3)),
                agent_tax_cents: Some(55_332),
                agent_tax_at: "2027-02-04 11:00:00".to_string(),
                agent_tax_by: "测试操作人".to_string(),
                agent_tax_source: "typed".to_string(),
                negative_note: String::new(),
            },
            &[
                r#""pay_method":"annual""#,
                r#""department_id":3"#,
                r#""agent_tax_cents":55332"#,
                r#""joined_by":"rule""#,
            ],
        );
        check(
            "PayMember 不计发、没录扣缴端税额",
            PayMember {
                included: false,
                off_reason: "secondment".to_string(),
                department_id: None,
                agent_tax_cents: None,
                joined_by: JoinSource::Manual,
                ..PayMember {
                    id: PayMemberId(13),
                    period_id: PayPeriodId(1),
                    employee_id: EmployeeId(4),
                    pay_method: PayMethod::Monthly,
                    included: true,
                    off_reason: String::new(),
                    off_note: String::new(),
                    joined_by: JoinSource::Rule,
                    active: true,
                    department_id: None,
                    agent_tax_cents: None,
                    agent_tax_at: String::new(),
                    agent_tax_by: String::new(),
                    agent_tax_source: String::new(),
                    negative_note: String::new(),
                }
            },
            &[
                r#""pay_method":"monthly""#,
                r#""department_id":null"#,
                r#""agent_tax_cents":null"#,
                r#""joined_by":"manual""#,
            ],
        );
        check(
            "PayEntry 手工录入",
            PayEntry {
                id: PayEntryId(30),
                member_id: PayMemberId(12),
                item_id: PayItemId(9),
                amount_cents: Some(30_000),
                system_cents: None,
                text_value: String::new(),
                origin: EntryOrigin::Manual,
            },
            &[
                r#""amount_cents":30000"#,
                r#""system_cents":null"#,
                r#""origin":"manual""#,
            ],
        );
        check(
            "PayEntry 按扣缴端的数改过的个人所得税",
            PayEntry {
                id: PayEntryId(31),
                member_id: PayMemberId(12),
                item_id: PayItemId(20),
                amount_cents: Some(55_332),
                system_cents: Some(55_330),
                text_value: String::new(),
                origin: EntryOrigin::Override,
            },
            &[r#""system_cents":55330"#, r#""origin":"override""#],
        );
        check(
            "PayAdjustment",
            PayAdjustment {
                id: PayAdjustmentId(31),
                period_id: PayPeriodId(2),
                employee_id: EmployeeId(2),
                kind: AdjustmentKind::BackPay,
                amount_cents: 1_000_000,
                tax_method: TaxMethod::Merged,
                category: None,
                in_gross: false,
                in_union_base: false,
                reason: "编造的补发".to_string(),
                origin_period_id: Some(PayPeriodId(1)),
                auto: false,
                voided: false,
            },
            &[
                r#""kind":"back_pay""#,
                r#""tax_method":"merged""#,
                r#""category":null"#,
                r#""origin_period_id":1"#,
            ],
        );
        check(
            "PayAdjustment 税款差额",
            PayAdjustment {
                id: PayAdjustmentId(32),
                period_id: PayPeriodId(2),
                employee_id: EmployeeId(2),
                kind: AdjustmentKind::TaxDifference,
                amount_cents: -12_000,
                tax_method: TaxMethod::None,
                category: Some(NoTaxCategory::CollectTax),
                in_gross: false,
                in_union_base: false,
                reason: "编造的税款差额".to_string(),
                origin_period_id: Some(PayPeriodId(1)),
                auto: false,
                voided: false,
            },
            &[
                r#""kind":"tax_difference""#,
                r#""amount_cents":-12000"#,
                r#""tax_method":"none""#,
                r#""category":"collect_tax""#,
            ],
        );
        check(
            "TaxDeduction",
            TaxDeduction {
                id: TaxDeductionId(5),
                employee_id: EmployeeId(2),
                kind: "child_education".to_string(),
                amount_cents: 200_000,
                start_month: tax(2027, 1),
                end_month: None,
                note: String::new(),
                voided: false,
            },
            &[r#""start_month":"2027-01""#, r#""end_month":null"#],
        );
        check(
            "TaxDeduction 有截止期",
            TaxDeduction {
                end_month: Some(tax(2027, 12)),
                ..TaxDeduction {
                    id: TaxDeductionId(6),
                    employee_id: EmployeeId(2),
                    kind: "housing_loan".to_string(),
                    amount_cents: 1_000_000,
                    start_month: tax(2027, 1),
                    end_month: None,
                    note: String::new(),
                    voided: false,
                }
            },
            &[r#""start_month":"2027-01""#, r#""end_month":"2027-12""#],
        );
        check(
            "TaxOpening",
            TaxOpening {
                id: TaxOpeningId(6),
                employee_id: EmployeeId(2),
                tax_year: 2027,
                as_of_month: tax(2027, 1),
                cumulative_income_cents: 17_600_000,
                cumulative_special_deduction_cents: 2_156_000,
                cumulative_extra_deduction_cents: 2_000_000,
                cumulative_tax_cents: 506_640,
                months_employed: 1,
                source: "typed".to_string(),
                note: String::new(),
            },
            &[
                r#""as_of_month":"2027-01""#,
                r#""tax_year":2027"#,
                r#""months_employed":1"#,
            ],
        );
        check(
            "PaySnapshot",
            PaySnapshot {
                id: SnapshotId(1),
                period_id: PayPeriodId(1),
                employee_id: EmployeeId(2),
                document_json: r#"{"format":1}"#.to_string(),
                result_json: r#"{"included":true}"#.to_string(),
                appendix_json: "[]".to_string(),
                taken_at: "2027-02-05 09:00:00".to_string(),
                taken_by: "测试操作人".to_string(),
            },
            &[r#""appendix_json":"[]""#, r#""employee_id":2"#],
        );
    }

    #[test]
    fn text_adapters_accept_only_what_the_program_writes() {
        #[derive(Serialize, Deserialize, PartialEq, Debug)]
        struct Sample {
            #[serde(with = "crate::pay_model::year_month")]
            month: YearMonth,
            #[serde(with = "crate::pay_model::optional_year_month")]
            until: Option<YearMonth>,
            #[serde(with = "crate::pay_model::day")]
            day: Date,
            #[serde(with = "crate::pay_model::optional_day")]
            maybe: Option<Date>,
            #[serde(with = "crate::pay_model::day_range")]
            range: Option<(Date, Date)>,
        }
        let full = Sample {
            month: ym(2027, 3),
            until: Some(ym(2027, 12)),
            day: day(2027, 3, 15),
            maybe: Some(day(2027, 4, 1)),
            range: Some((day(2027, 3, 15), day(2027, 3, 31))),
        };
        let text = serde_json::to_string(&full).unwrap();
        assert_eq!(
            text,
            r#"{"month":"2027-03","until":"2027-12","day":"2027-03-15","maybe":"2027-04-01","range":["2027-03-15","2027-03-31"]}"#
        );
        assert_eq!(serde_json::from_str::<Sample>(&text).unwrap(), full);
        let empty = Sample {
            until: None,
            maybe: None,
            range: None,
            ..full
        };
        let text = serde_json::to_string(&empty).unwrap();
        assert_eq!(
            text,
            r#"{"month":"2027-03","until":null,"day":"2027-03-15","maybe":null,"range":null}"#
        );
        assert_eq!(serde_json::from_str::<Sample>(&text).unwrap(), empty);
        // 程序不会写出的写法一律报错，不猜
        for (bad, what) in [
            (
                r#"{"month":"2027-3","until":null,"day":"2027-03-15","maybe":null,"range":null}"#,
                "年月不补零",
            ),
            (
                r#"{"month":"202703","until":null,"day":"2027-03-15","maybe":null,"range":null}"#,
                "年月的别的写法",
            ),
            (
                r#"{"month":"2027-03","until":null,"day":"2027/3/15","maybe":null,"range":null}"#,
                "日期的别的写法",
            ),
            (
                r#"{"month":"2027-03","until":"bogus","day":"2027-03-15","maybe":null,"range":null}"#,
                "可空的年月认不出",
            ),
            (
                r#"{"month":"2027-03","until":null,"day":"2027-03-15","maybe":"2027-04","range":null}"#,
                "可空的日期只写到月",
            ),
            (
                r#"{"month":"2027-03","until":null,"day":"2027-03-15","maybe":null,"range":["2027-03-15","bogus"]}"#,
                "起止日认不出",
            ),
            (
                r#"{"month":202703,"until":null,"day":"2027-03-15","maybe":null,"range":null}"#,
                "年月写成了数字",
            ),
        ] {
            assert!(
                serde_json::from_str::<Sample>(bad).is_err(),
                "{what}：{bad}"
            );
        }
    }
}
