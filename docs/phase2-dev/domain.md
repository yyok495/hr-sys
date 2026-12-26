# HR_SYS 二期第 1 步「月度工资表」—— 领域计算分册

> 日期：2026-12-21；2026-12-22 按总纲修订版（第八章 8.3、8.6、8.7）回改　　状态：**设计草案，待评审**。
> 依据：总纲与共享契约 `docs/phase2-dev-plan.md`（下文记作"总纲"，引用它的节号；表、字段、函数签名的**名字以它第三章为准**）；二期工作方案 `docs/phase2-plan.md`（记作"二期方案"，规则的出处标它的节号）；项目规范 `AGENTS.md`；`crates/hr-domain/src` 的现有代码（下文引用的 `路径:行号` 都是编写本分册时读过的）。
> 本分册只写 `hr-domain` 六个模块的内部设计：模块划分、每个公式的算法步骤和取整位置、期初累计数与快照、全部单元测试的用例清单（含期望值）。存储与服务在 `service.md`，页面在 `ui.md`，验收记录在 `delivery.md`。
> 编写本分册时**没有运行 cargo**，没有打开 `data/` 和 `target/release/演示版`，没有改动任何已有文件。第四部分的期望值是编写时在仓库外、按本分册写的步骤用 Python 的 `decimal`（28 位精度、五也进位）另算一遍得到的，**不是 Rust 单元测试的运行结果**；施工时单元测试跑出不同的数，先查实现。
> 文中的金额、比例都是说明用的数，不是任何人的真实工资；人名一律用"某"，不出现证件号、电话、卡号。
> "默认口径"指总纲 1.4 表里按二期方案第 10 章的建议答案做的事，答复来了按那一表"答复不同时要改什么"处理；"参考值"是"按现行……填入"按钮填的数，政策类数值的现行有效性没有重新核对（总纲 1.6 第 3 条）。写"未核实"的地方，施工前要先核实。
> **修订记录（交叉评审第 2 轮，按总纲修订版回改）**：`AdjustmentInput` 改成七个字段、`EmployeePayInput` 加 `overrides`（1.2、2.10）；`RULES` 加 `pay.close_change_ratio`、`PayRuleSet` 加字段（2.3）；结构化参数的六个编解码函数进了签名（1.2），做法和测试在 2.3、4.3；同一期的后几笔补认领扣除额（2.9）；`history` 的其他扣除按"应扣"算、不计发的前几笔 `sibling` 也记 `Some`（3.1）；封账后的税额差异记成"税款差额"（2.10、2.12、3.1）；`check_opening` 的参数按 `as_of_month` 那一期取（3.1）。逐条的裁定和还开着的口子见 5.2。
> **第 3 轮（按总纲 8.7 回改）**：`pay.close_change_ratio` 没有任何版本时取参考值 0.10、不再当缺参数报错（1.2 的注释、2.3 的 `resolve`、4.3 新增一个测试）；`payroll_run::tax_amounts` 的签名进了 1.2（和总纲 3.3 逐字一致）；`EmployeeTaxContext` 抄了总纲的三段说明——不计发的人 `tax` 装配成零、只数同期前几笔里计发的那些笔——2.9 的表和 3.1 第 5 条补了同样的话；5.2 第 15～17 条标明已采纳。

## 〇、约定

- **金额**：文中带千分位的小数是"元"（12,345.67）；代码和测试里一律是整数"分"（`1_234_567`），类型 `i64`，全程不用浮点（红线 6、总纲 2.2）。
- **比例和中间值**：`rust_decimal::Decimal`，28 位有效数字。比例最多 4 位小数。每个公式只在最后一步取整一次，不拿取过整的数再去乘比例（总纲 2.2）。
- **取整**：本分册说"四舍五入"一律指 `RoundingStrategy::MidpointAwayFromZero`（五也进位、远离零），和一期一致（`crates/hr-domain/src/money.rs:3-4`）；说"向下""向上"指 `RoundMethod::Floor`（向负无穷）、`RoundMethod::Ceil`（向正无穷）。
- **日期和年月**：日期是 `hr_domain::civil::Date`（jiff），按月登记的是 `hr_domain::dates::YearMonth`；工资月份 `PayMonth` 和税款所属期 `TaxPeriod` 是两个不同的类型，互相传不过去（总纲 2.2）。
- **错误**：`DomainError { field, message }`（`crates/hr-domain/src/error.rs:11-16`），文字直接给使用者看，说清"哪一项、为什么、怎么改"。
- **出处**：算法规则标二期方案的节号（"二期方案 5.4"）；表、字段、签名标总纲的节号（"总纲 3.3"）；一期代码标 `路径:行号`。

## 一、模块划分

### 1.1 新增和修改的文件

全部落在现有的 `hr-domain` 里，不新增 crate、不新增依赖（总纲 2.1）。文件归属照总纲 4.2。

| 模块 | 新增 / 修改 | 归属 | 管什么 |
|---|---|---|---|
| `money.rs` | 修改 | WP3 | 新增两个取整函数 `decimal_to_cents`、`round_to_multiple` |
| `pay_model.rs` | 新增 | WP1 | 十张表对应的结构、枚举、10 个编号类型、工资项目的编码常量、`PayMonth` / `TaxPeriod` / `PayPolicy`、取整方式的类型 `Rounding` / `RoundMethod`，以及快照里日期、年月的文本形式 |
| `pay_rule.rs` | 新增 | WP3 | 带生效月份的参数：清单 `RULES`、校验、按月份取值、`PayRuleSet`；预扣率表的类型；结构化参数"值文本 ↔ 行"的编解码；发薪日 |
| `tax.rs` | 新增 | WP5 | 个税累计预扣的两个公式、同一税款所属期多笔的合并、落在同一期的工资月份的归并 |
| `payroll.rs` | 新增 | WP6 | 单人的公式：薪酬标准、不足月折算、年薪制和固定月金额、工会经费、手工项取整 |
| `payroll_run.rs` | 新增 | WP7 | 整月计算：`PeriodInput` / `PeriodOutput` 和 `calculate` |
| `snapshot.rs` | 新增 | WP8 | 快照文档的编解码、复算与比对 |
| `lib.rs` | 修改 | WP1 | 登记六个模块 |
| `model.rs` | 修改 | WP1 | `define_id!` 加上 serde 派生并在末尾 `pub(crate) use define_id;`；`ItemAttrs` 加 `pay` 字段；新增的编码常量 |

模块之间只能从上往下用：`money` ← `pay_model` ← `pay_rule` ← `tax` ← `payroll` ← `payroll_run` ← `snapshot`。`tax` 不依赖 `payroll`，`payroll` 也不依赖 `tax`——单人公式（`payroll.rs`）里不算个税，个税由 `calculate` 的第 7 步调用 `tax`。

**`define_id!` 的决定**（总纲 2.1 末尾留给本分册）：10 个新编号类型定义在 `pay_model.rs` 里，WP1 在 `model.rs` 末尾加一行 `pub(crate) use define_id;`。同时给这个宏加上 `Serialize, Deserialize` 派生——快照里要带 `EmployeeId`、`PayMemberId`，现有的编号类型没有 serde（`crates/hr-domain/src/model.rs:12-24`）。派生对一期的编号类型没有别的影响：单字段的元组结构序列化成它里面那个整数。

### 1.2 每个模块的职责和对外签名

下面的签名和总纲 3.3 逐字一致，不在这里改；标"本分册补充"的是总纲没有列、施工时要有或建议有的东西（1.3 节）。`Date` 是 `jiff::civil::Date`，`Decimal` 是 `rust_decimal::Decimal`，`YearMonth` 是 `hr_domain::dates::YearMonth`。

#### money.rs（WP3）

```rust
/// 十进制的"分"取整成整数"分"：四舍五入，五也进位（远离零）。每个公式只在最后一步调用一次。
pub fn decimal_to_cents(value: Decimal) -> Result<i64, MoneyError>;
/// 整数"分"取整到某个单位的整数倍：unit_cents = 100 是到元，1000 是到十元。
pub fn round_to_multiple(cents: i64, unit_cents: i64, method: RoundMethod) -> i64;
```

#### pay_model.rs（WP1）

和表一一对应的结构 `PayItem`、`PayRule`、`SalaryStandard`、`PayPeriod`、`PayMember`、`PayEntry`、`PayAdjustment`、`TaxDeduction`、`TaxOpening`、`PaySnapshot` 的字段同总纲 3.1.1～3.1.10，这里不重复。都带 `Debug, Clone, PartialEq, Eq`；会进快照的那几个（见 3.2 节）另带 `Serialize, Deserialize`。枚举都有 `as_str()`（存库文字）、`parse()`（认不出时按表 1.1 的兜底）、`label()`（界面名称），写法同一期的 `ItemStatus`（`crates/hr-domain/src/model.rs:51-84`）。

```rust
/// 10 个编号类型，写法同一期的 EmployeeId。
pub struct PayItemId(pub i64);        pub struct PayRuleId(pub i64);
pub struct SalaryStandardId(pub i64); pub struct PayPeriodId(pub i64);
pub struct PayMemberId(pub i64);      pub struct PayEntryId(pub i64);
pub struct PayAdjustmentId(pub i64);  pub struct TaxDeductionId(pub i64);
pub struct TaxOpeningId(pub i64);     pub struct SnapshotId(pub i64);

/// 工资项目的种类（数据字典「工资项目类别」）：input 输入 / earning 发放项 / deduction 扣款项 / subtotal 小计 / text 文字。
pub enum PayItemKind { Input, Earning, Deduction, Subtotal, Text }
/// 工资项目的数值来源：employee 档案 / standard 薪酬标准 / manual 手工 / formula 公式。
pub enum PaySource { Employee, Standard, Manual, Formula }
/// 公式槽（含义固定，见 2.10）。每个槽在启用的项目里只能有一个。
pub enum PayFormula {
    FixedFromAnnual, AdvanceFromAnnual, StandardAmount, Gross, SocialTotal, IncomeTax,
    DeductionTotal, AfterTax, UnionFee, NetPay,
}
/// 计税属性：none 与计税无关 / taxable 计入应税收入 / pre_tax_insurance 税前扣除的三险一金 / other_deduction 其他扣除。
pub enum TaxAttribute { None, Taxable, PreTaxInsurance, OtherDeduction }
/// 取整方式：到分；到元；到十元（后两种各带一种取整方法）。存库文字见 as_str。
pub enum Rounding { Cent, Yuan(RoundMethod), TenYuan(RoundMethod) }
/// 取整方法：HalfUp 四舍五入（五也进位、远离零）/ Floor 向下（负无穷）/ Ceil 向上（正无穷）。
pub enum RoundMethod { HalfUp, Floor, Ceil }

/// 薪酬标准和名单口径的发法：annual 年薪制 / monthly 固定月金额。
pub enum PayMethod { Annual, Monthly }
pub enum StandardSource { Manual, EarlyRetirement }
pub enum PeriodStatus { Open, Closed, Voided }
pub enum JoinSource { Rule, Manual }
pub enum EntryOrigin { Manual, Calculated, Override }
/// 一次性发放和补差的种类：one_off 一次性发放 / back_pay 补发 / back_deduct 补扣 / tax_difference 税款差额（补充口径 C）。
pub enum AdjustmentKind { OneOff, BackPay, BackDeduct, TaxDifference }
/// 计税方式：merged 并入当月 / separate 单独计税 / none 不计税（税款差额固定是它）。
pub enum TaxMethod { Merged, Separate, None }
/// 不计税的名目：reissue 退票重发 / refund_tax 退还多扣的税款 / collect_tax 补收少扣的税款 / arrears 补扣欠扣。
pub enum NoTaxCategory { Reissue, RefundTax, CollectTax, Arrears }
```

`PayAdjustment.category` 的领域类型是 `Option<NoTaxCategory>`（总纲 3.1.7 修订版采纳了本分册第一版的提议，5.2 第 8 条）：库里的列允许空串、默认就是空串，只有 `tax_method = none` 时才必填；仓储按"空串 ↔ 没有"读写。税款差额（`AdjustmentKind::TaxDifference`）也是"不计税"的一种：名目只能是"退还多扣的税款"（金额为正）或"补收少扣的税款"（金额为负），计税方式固定 `none`、不勾"计入应发"和"计入工会经费基数"（总纲 3.1.7、补充口径 C）。这些约束在保存时由服务层拦（`service.md` 4.6），`calculate` 里另有防呆（2.10 第 7 步）。

```rust
/// 工资月份：劳动对应的月份。和税款所属期是两种东西，故意不共用一个类型。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub struct PayMonth(pub YearMonth);
impl PayMonth {
    pub fn new(year: i16, month: i8) -> Option<Self>;
    pub fn of(date: Date) -> Self;                 // 某一天所在的月
    pub fn parse(text: &str) -> Option<Self>;      // 只认 YYYY-MM
    pub fn display(self) -> String;                // "2027-01"
    pub fn first_day(self) -> Option<Date>;
    pub fn last_day(self) -> Option<Date>;
    pub fn previous(self) -> Option<Self>;
    pub fn next(self) -> Option<Self>;
}

/// 税款所属期：这笔工资在个税申报里算哪个月。derive 同 PayMonth。
pub struct TaxPeriod(pub YearMonth);
impl TaxPeriod {
    /* 同上，另加： */
    pub fn tax_year(self) -> i16;                  // 纳税年度 = 公历年份
    pub fn is_first_of_year(self) -> bool;         // 是不是这个纳税年度的第一个税款所属期（1 月）
}

/// 挂在数据字典「在岗状态」取值上的工资口径：这个人进不进工资表、按哪一种发法。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum PayPolicy { Annual, Monthly, Excluded }
/// 取值上没挂这个属性时按编码给的默认口径（总纲 3.2、二期方案 6.3）：
/// 在岗 → 年薪制；待岗、内退 → 固定月金额；未入职、离职、退休 → 不进；认不出的编码 → 不进。
pub fn default_policy(status_code: &str) -> PayPolicy;
```

`PayMonth::parse` 只认 `YYYY-MM`，不复用 `YearMonth::parse`（它连 `2027年1月`、`202701` 也认，`crates/hr-domain/src/dates.rs:78-84`）：库里和快照里的写法是固定的，认不出就是数据有问题，不该悄悄接受别的写法。`next()` 是 `YearMonth::from_index(index + 1)`，年份超出范围时返回 `None`（同一期 `previous()` 的写法，`dates.rs:58-61`）。

`ItemAttrs` 加一个字段 `pub pay: Option<PayPolicy>`（`crates/hr-domain/src/model.rs:188-195`）。旧库里存的属性 JSON 没有这一项，serde 读成 `None`（`Option` 字段缺省即可），再由 `default_policy` 兜底——同一期名册口径的写法（`crates/hr-domain/src/roster.rs:63-95`）。

`model.rs` 里新增的编码常量（总纲 3.8）：字典类型 `pay_item_category`、`deduction_kind`、`pay_off_reason`；操作类型 `calculate`、`close_period`、`tax_check`、`adjust`、`replay`；对象种类十张表的名字加 `salary_standard`。`pay_model.rs` 里 `codes::pay_item::*` 是总纲 3.4 那张表的 25 个项目编码（`employee_no`、`name`、…、`remark`）。

**表 1.1　枚举 `parse()` 认不出文字时的兜底**（技术上的默认做法，评审可以推翻；每个兜底在 4.2 节都有测试盯住）

| 枚举 | 兜底成 | 为什么 |
|---|---|---|
| `PayItemKind` | `Input` | 不进任何合计，最不容易算错钱 |
| `PaySource` | `Manual` | 库里这一列的默认值 |
| `TaxAttribute` | `None` | 同上 |
| `Rounding` | `Cent` | 同上；到分等于不取整 |
| `ItemStatus` | `Inactive` | 一期已有的写法 |
| `PayMethod` | `Annual` | 名单口径认不出时按多数人的发法，算不出来会进 `problems`，不会悄悄算错 |
| `StandardSource` | `Manual` | 库里这一列的默认值 |
| `PeriodStatus` | `Closed` | 认不出的状态按已封账处理：宁可拦住修改，也不放开（红线 4） |
| `JoinSource`、`EntryOrigin` | `Rule`、`Manual` | 库里这两列的默认值 |
| `AdjustmentKind` | `OneOff` | 一次性发放对金额的符号没有要求 |
| `TaxMethod` | `Merged` | 认不出时宁可多计收入：多扣的税年度汇算能退，漏计的收入退不回来 |
| `NoTaxCategory` | （`Option` 的 `None`） | 没有名目 |

#### pay_rule.rs（WP3）

```rust
pub enum RuleScope { PayMonth, TaxPeriod }        // 按工资月份取值 / 按税款所属期取值
pub enum RuleKind { Ratio, Number, Amount, Choice(&'static [(&'static str, &'static str)]), Rounding, Structured }
pub struct RuleSpec {
    pub key: &'static str, pub label: &'static str, pub default: &'static str,
    pub kind: RuleKind, pub scope: RuleScope, pub description: &'static str,
}
pub const RULES: &[RuleSpec];                     // 清单见总纲 3.5
pub fn spec(key: &str) -> Option<&'static RuleSpec>;
pub fn default_value(key: &str) -> Option<&'static str>;      // "按现行……填入"用的参考值
pub fn validate_rule(key: &str, value: &str) -> Result<(), DomainError>;
/// 生效月份不晚于 month 的最新一条未作废记录。month 的种类由 spec(key).scope 决定，调用方负责换算。
pub fn effective<'a>(rules: &'a [PayRule], key: &str, month: YearMonth) -> Option<&'a PayRule>;
pub struct UnionRule { pub ratio: Decimal, pub base: UnionBase, pub round_base: Rounding, pub round_fee: Rounding }
pub enum UnionBase { AfterTax, Gross }            // 基数：税后工资 T / 应发工资 J
pub struct ProrationRule { pub basis: ProrationBasis, pub month_paid_days: Decimal }
pub enum ProrationBasis { PaidDays, CalendarDays }  // 在职计薪天数 ÷ 月计薪天数 / 在职日历天数 ÷ 当月日历天数
pub struct PayRuleSet {                           // 算一个月要用的全部参数，已按各自的归期取好
    pub fixed_ratio: Decimal, pub performance_ratio: Decimal, pub advance_ratio: Decimal,
    pub union_fee: UnionRule, pub proration: ProrationRule, pub holidays: Vec<Date>, pub tax: TaxParams,
    pub close_change_ratio: Decimal,             // 封账确认框里"变化大"的阈值（修订版新增）；只给 close_check 用，calculate 不读它。
                                                  // 没有任何版本时是参考值 0.10（见 resolve 的说明，第 2 轮修订）
}
/// 按工资月份和税款所属期把 RULES 里"计算要用"的键一次取齐；缺哪一项就报错说明去哪里填。
/// 例外两个（都不该拦住算工资）：
/// - pay.holidays 没有任何版本时当成空清单（修订版，领域分册 5.2 第 13 条）——使用者没有节假日可录时也要能算工资。
/// - pay.close_change_ratio 没有任何版本时取参考值（default_value，现值 0.10；第 2 轮修订，评审意见 3）——它只影响封账确认框的标黄，
///   正式库的使用者没点"填入"之前也必须能算工资、能封账。close_check 用的阈值就取自同一个月 resolve 的结果，不另取。
pub fn resolve(rules: &[PayRule], month: PayMonth, tax_period: TaxPeriod) -> Result<PayRuleSet, DomainError>;
pub struct PaydayRule { pub day: u8, pub lag_months: u8 }   // 几号发（31 表示月末）；0 当月发当月，1 次月发上月
pub fn resolve_payday(rules: &[PayRule], month: PayMonth) -> Result<Option<PaydayRule>, DomainError>;  // 没设置返回 None
/// 新建月份时带出计划发放日期；rule 为 None 时返回 None（界面上让使用者直接填日期）。
pub fn default_pay_date(rule: Option<&PaydayRule>, month: PayMonth) -> Option<Date>;
pub fn parse_ratio(text: &str) -> Result<Decimal, DomainError>;
pub fn parse_rounding(text: &str) -> Result<Rounding, DomainError>;
// 修订版：预扣率表的三个类型定义在这里（WP3 就能用），tax.rs 里 pub use 转出——领域分册 5.2 第 3 条。
pub struct WithholdingBracket { pub up_to_cents: Option<i64>, pub rate: Decimal, pub quick_deduction_cents: i64 }
pub struct WithholdingTable { pub brackets: Vec<WithholdingBracket> }       // 按上限从小到大；最后一级上限为 None
pub struct TaxParams { pub basic_deduction_cents: i64, pub table: WithholdingTable }
// 修订版新增：结构化参数"值文本 ↔ 行"的编解码。界面上的结构化编辑器和历史版本对话框只能用它们，不自己拼 JSON
// （金额要写成十进制文本，拼错就是红线 6 的事）——界面分册 8.1 第 3 条。
pub struct DeductionStandard { pub kind: String, pub monthly_cents: Option<i64>, pub note: String }
pub fn parse_withholding_table(value: &str) -> Result<WithholdingTable, DomainError>;
pub fn format_withholding_table(table: &WithholdingTable) -> String;
pub fn parse_deduction_standards(value: &str) -> Result<Vec<DeductionStandard>, DomainError>;
pub fn format_deduction_standards(standards: &[DeductionStandard]) -> String;
pub fn parse_holidays(value: &str) -> Result<Vec<Date>, DomainError>;
pub fn format_holidays(days: &[Date]) -> String;
/// 和 resolve 取的是同一批版本，返回"键 → 生效月份和值"，写 pay_period.rule_versions_json 用（领域分册 1.3）。
/// 缺省取参考值的那两个键（没有任何版本时）不在返回的表里。
pub fn resolved_versions(rules: &[PayRule], month: PayMonth, tax_period: TaxPeriod) -> Result<BTreeMap<String, (YearMonth, String)>, DomainError>;
```

**税表的类型放在这里**：`WithholdingBracket`、`WithholdingTable`、`TaxParams` 由 WP3 定义在 `pay_rule.rs`，WP5 在 `tax.rs` 里写一行 `pub use super::pay_rule::{TaxParams, WithholdingBracket, WithholdingTable};`——`hr_domain::tax::TaxParams` 这个路径照样能用。理由是 `pay_rule::resolve` 返回的 `PayRuleSet` 里就有 `tax: TaxParams`，而 WP5 要等 WP3 做完才能开工（总纲 4.4 的领域主线 `WP1 → WP3 → WP5`）。这是本分册第一版提出、总纲修订版采纳的（5.2 第 3 条）。

**结构化参数的编解码**（修订版采纳界面分册 8.1 第 3 条）：`parse_*` 把值文本变成行、顺带做校验（`validate_rule` 对这三个键就是调它）；`format_*` 把行写回规范的值文本——工资规则页面的结构化编辑器（WP31）和历史版本对话框只用这两个方向，不自己拼 JSON。格式、每个函数的做法和测试在 2.3、4.3。

#### tax.rs（WP5）

```rust
pub use super::pay_rule::{TaxParams, WithholdingBracket, WithholdingTable};   // 定义在 pay_rule.rs（修订版），这里转出
/// 本纳税年度"本期之前"的累计数：不含同一税款所属期里前几笔的收入、扣除、税额（那三项走 sibling 和 already_withheld_cents）。
/// months_employed 含本期里前几笔已经认领的月份——服务层把它数进来，领域层看到 claims_month = false 就不再加一个月。
/// tax_paid_cents 是实际扣缴的数：已按扣缴端改过的 R 按改过的数算，扣掉了税款差额（总纲 3.1.7）。
/// extra_deduction_cents 里来自扣除记录的部分按扣除记录现行的起止月份算"应扣"，不取已封账月份当时记的数；
/// 手工填的"其他扣除"项（企业年金之类）仍取各份快照里的数。装配在服务层（3.1 节、`service.md` 3.4）。
pub struct TaxHistory {
    pub income_cents: i64, pub special_deduction_cents: i64, pub extra_deduction_cents: i64,
    pub tax_paid_cents: i64, pub months_employed: u32,
}
pub struct TaxPeriodAmounts { pub income_cents: i64, pub special_deduction_cents: i64, pub extra_deduction_cents: i64 }
/// 累计预扣预缴应纳税所得额 × 预扣率 − 速算扣除数（国税总局公告 2018 年第 61 号第六条）；结果为负按 0。
pub fn tax_on_cumulative(taxable_cents: i64, table: &WithholdingTable) -> Result<i64, DomainError>;
pub struct TaxResult {
    pub taxable_cents: i64,          // 累计预扣预缴应纳税所得额
    pub period_tax_cents: i64,       // 这一期各笔合在一起的应预扣预缴税额
    pub this_tax_cents: i64,         // 本笔 = period_tax_cents − already_withheld_cents
    pub cumulative: TaxHistory,      // 本期之后的累计，核对时显示用
}
/// 算一笔工资的个税。
/// - current：本税款所属期各笔的合计（应发 + 并入当月的调整、税前扣除的三险一金、当月的专项附加扣除和其他扣除）。
/// - already_withheld_cents：这一期里别的工资月份已经计提（已封账）的税额。
/// - claims_month：本笔是否认领"这一期的减除费用和任职月份"——同一期的第一笔为 true，后面的为 false。
pub fn tax_for_period(history: &TaxHistory, current: &TaxPeriodAmounts, already_withheld_cents: i64,
                      claims_month: bool, params: &TaxParams) -> Result<TaxResult, DomainError>;
pub struct TaxPeriodGroup { pub tax_period: TaxPeriod, pub months: Vec<PayMonth> }
/// 落在同一个税款所属期的工资月份（按税款所属期归并，月份从小到大）；只返回有两个及以上的组。
pub fn shared_tax_periods(periods: &[(PayMonth, TaxPeriod)]) -> Vec<TaxPeriodGroup>;
```

#### payroll.rs（WP6）

```rust
/// 同一个人各段不重叠、金额不为负、截止月份不早于生效月份。
pub fn check_segments(segments: &[SalaryStandard]) -> Result<(), DomainError>;
/// 某个月生效的那一段（生效月份 ≤ month ≤ 截止月份）；没有返回 None；有两段重叠返回错误。
pub fn standard_for<'a>(segments: &'a [SalaryStandard], method: PayMethod, month: PayMonth)
    -> Result<Option<&'a SalaryStandard>, DomainError>;
/// 从 from 到 to（两头都算）之间的在职计薪天数：周一到周五，加上节假日清单里的日子（二期方案 5.3 的定义）。
pub fn paid_days(from: Date, to: Date, holidays: &[Date]) -> u32;
pub struct DayCount { pub factor_days: u32, pub basis_days: Decimal }   // 分子（在职天数）和分母
/// 不足整月的折算系数：整月返回 None（系数为 1）；from、to 是这个月里在职的起止日（含）。
pub fn proration(employed_from: Date, employed_to: Date, rule: &ProrationRule, holidays: &[Date])
    -> Result<Option<DayCount>, DomainError>;
/// 年度薪酬 × 比例 ÷ 12（× 折算系数），只在最后取整一次。固定工资、预发绩效都用它。
pub fn apply_ratio(annual_cents: i64, ratio: Decimal, days: Option<&DayCount>) -> Result<i64, DomainError>;
/// 固定月金额（× 折算系数）。
pub fn monthly_amount(monthly_cents: i64, days: Option<&DayCount>) -> Result<i64, DomainError>;
/// 工会经费：基数先按 round_base 取整，乘比例，再按 round_fee 取整（二期方案 5.3）。
pub fn union_fee(base_cents: i64, rule: &UnionRule) -> Result<i64, DomainError>;
/// 按项目的取整方式取整一个手工录入的数。
pub fn round_item(cents: i64, rounding: Rounding) -> i64;
```

#### payroll_run.rs（WP7）

```rust
/// 算一个工资月份需要的全部输入（不碰数据库；快照存的就是它）。所有字段都 Serialize / Deserialize。
pub struct PeriodInput {
    pub month: PayMonth,
    pub tax_period: TaxPeriod,
    pub items: Vec<PayItem>,          // 当时的工资项目和属性
    pub rules: Vec<PayRule>,          // 当时用到的每一个参数的版本
    pub employees: Vec<EmployeePayInput>,
}
pub struct EmployeePayInput {
    pub employee_id: EmployeeId,
    pub employee_no: String,          // 冻结显示用的文字
    pub name: String,
    pub department_name: String,
    pub member_id: Option<PayMemberId>,          // 编辑中的月份有；复算时从快照读
    pub pay_method: PayMethod,                   // 名单口径
    pub included: bool,
    pub standard: Option<StandardRef>,           // 取的是哪一段：编号、生效月份、金额
    pub employed: Option<(Date, Date)>,          // 这个月里在职的起止日；整月为 None
    pub manual: Vec<(String, Option<i64>)>,      // 手工项：项目编码 → 录入的数（没填为 None）
    pub texts: Vec<(String, String)>,            // 文字项：项目编码 → 内容
    pub adjustments: Vec<AdjustmentInput>,       // 本月落到这个人名下的一次性发放和补差（含税款差额）
    pub overrides: Vec<(String, i64)>,           // 被手工改过的计算项：项目编码 → 生效的数（第 1 步只有 R；修订版新增，服务分册 0.2 第 1 条）
    pub tax: EmployeeTaxContext,
}
pub struct StandardRef { pub id: i64, pub effective_from: YearMonth, pub amount_cents: i64 }
pub struct AdjustmentInput {
    pub id: i64, pub kind: AdjustmentKind, pub amount_cents: i64, pub tax_method: TaxMethod,
    pub category: Option<NoTaxCategory>, pub in_gross: bool, pub in_union_base: bool,   // kind、category、in_union_base 是修订版加的
}
pub struct EmployeeTaxContext {
    /// 不计发的人（included = false）由服务层整个装配成零：history 全零、sibling = None、already_withheld_cents = 0、claims_month = true、
    /// extra_deduction_cents = 0，只有 agent_tax_cents 照名单行。calculate 第 1 步本来就跳过他们；写零是为了快照里不留下"好像认领过扣除"的数
    /// （第 2 轮修订，存储与服务分册 3.3 第 9 步）。
    pub history: TaxHistory,                     // 期初累计数 + 本期之前各已封账月份的合计；装配规则见 TaxHistory 的注释和 WP9 的验收
    pub sibling: Option<TaxPeriodAmounts>,       // 同一税款所属期里别的工资月份（已计提）的合计
    pub already_withheld_cents: i64,
    pub claims_month: bool,
    /// 本笔认领的专项附加扣除和其他扣除的月合计。同一期只认领一次：同期前几笔里**计发**的那些笔已经认领的由本笔扣掉，
    /// 前几笔少认领的（封账之后才登记、起始月落在这一期的扣除记录）由本笔补上；不计发的笔按 0 计，不算"认领过"（第 2 轮修订，服务分册 3.4 第 6 步）
    pub extra_deduction_cents: i64,
    pub agent_tax_cents: Option<i64>,            // 封账前录入的扣缴端税额
}
pub struct PayLineResult {
    pub employee_id: EmployeeId,
    pub included: bool,
    pub amounts: BTreeMap<String, i64>,          // 项目编码 → 金额
    pub texts: BTreeMap<String, String>,
    pub overrides: Vec<String>,                  // 被手工改过的计算项的编码
    pub net_cents: Option<i64>,                  // 实发工资；这个人有错、算不出来时为 None
}
pub struct PayProblem { pub employee_id: EmployeeId, pub error: DomainError }
pub struct PeriodOutput {
    pub lines: Vec<PayLineResult>,               // 和输入里的 employees 一一对应、顺序相同
    pub problems: Vec<PayProblem>,                // 算不出来的人（有错的行金额为空，不影响别人）
    pub totals: BTreeMap<String, i64>,           // 合计行：只加"计发"的人
}
/// 整月计算。同一段输入永远得到同一个结果。
pub fn calculate(input: &PeriodInput) -> Result<PeriodOutput, DomainError>;
/// 一笔工资进个税的三项里"不含本笔认领的扣除额"的那部分：收入、专项扣除、手工的"其他扣除"（下面第 7 步的"本笔的三项"）。
/// calculate 第 7 步用它，服务层从已封账月份的快照取回一笔的数（装配 history、sibling 时）也用它——同一个定义只写这一处，
/// 改了才不会一处改一处漏（第 2 轮修订，领域分册 1.3 / 5.2 第 16 条、存储与服务分册 3.4 的请求）。
/// items 是这一笔用的工资项目和属性，adjustments 是这个人名下的调整记录，amounts 是取整之后的各项金额（第 6 步之后的，或快照里存的那份）。
/// 只看启用的手工项；amounts 里没有的编码按 0；不计发的人、算不出来的人三项都是 0。这里的 extra_deduction_cents 只有手工的"其他扣除"，
/// 本笔认领的扣除额由调用方另外加。整数分相加，溢出 → DomainError::general。
pub fn tax_amounts(items: &[PayItem], adjustments: &[AdjustmentInput], amounts: &BTreeMap<String, i64>) -> Result<TaxPeriodAmounts, DomainError>;
```

`PeriodInput` 的字段都要能序列化（WP8 的快照靠它）。按现有代码，`Date`、`YearMonth` 和 `define_id!` 的编号类型不能直接派生，总纲修订版定下的做法（文本适配、宏加派生）写在 3.2 节。被按扣缴端的数改过的 R 走 `EmployeePayInput.overrides`（修订版采纳了本分册和服务分册的提议，5.2 第 2 条）：服务层从 `origin = override` 的格装配，`calculate` 第 7 步采用它（2.10）。

#### snapshot.rs（WP8）

```rust
pub const SNAPSHOT_FORMAT: u32 = 1;
/// 一个人的快照：格式版本号 + 只含这一个人的 PeriodInput。自包含，复算不查库。
#[derive(Serialize, Deserialize)]
pub struct SnapshotDoc { pub format: u32, pub input: PeriodInput }
pub fn encode(doc: &SnapshotDoc) -> Result<String, DomainError>;
pub fn decode(json: &str) -> Result<SnapshotDoc, DomainError>;
pub struct ReplayDifference { pub item_code: String, pub stored_cents: i64, pub replayed_cents: i64 }
pub struct ReplayDiff { pub matched: bool, pub differences: Vec<ReplayDifference> }
/// 把快照里的输入原样再算一遍，和封账时存的金额逐项比。格式版本认不出来时报错，不猜。
pub fn replay(json: &str, stored: &PayLineResult) -> Result<ReplayDiff, DomainError>;
```

### 1.3 本分册补充的东西（总纲没有列，施工时要有或建议有）

都不改变总纲列出的名字和语义。前几个是计算本身需要的；其余是给服务层用的纯函数——放在 `hr-domain` 是为了公式只有一份。第一版列在这里的结构化参数编解码函数、`resolved_versions`，和第 2 轮列在这里的 `payroll_run::tax_amounts`，都已经进了总纲 3.3（修订版、第 2 轮修订，8.7），签名在 1.2，这里不再重复。

| 在哪个模块 | 补充什么 | 谁用 |
|---|---|---|
| `pay_model.rs` | `impl Rounding { pub fn unit_cents(self) -> i64 /* 1 / 100 / 1000 */; pub fn method(self) -> RoundMethod /* Cent 是 HalfUp */ }` | `round_item`、`union_fee` |
| `pay_model.rs` | `pub fn check_item_attrs(item: &PayItem) -> Result<(), DomainError>`：扣款项不能同时勾"计入应发"和"计入社保合计"（2.10 第 5、6 步会把它减两次）；带公式的项目四个属性不能改这一点由服务层拦 | 服务层保存工资项目时（WP14） |
| `tax.rs` | `impl TaxHistory { pub fn accumulated(parts: &[TaxHistory]) -> Result<TaxHistory, DomainError> }`：逐项相加，溢出报错 | 服务层装配 `history`（3.1 节） |
| `tax.rs` | `pub fn check_opening(opening: &TaxOpening, params: &TaxParams) -> Result<Option<DomainError>, DomainError>`：`Err` 是不能保存的错误，`Ok(Some(..))` 是提醒。`params` 由调用方按"税款所属期 = `opening.as_of_month`"那一期取好传进来（3.1 节） | 保存期初累计数时（WP13）。个税参数还没设置时服务层不调它、跳过依赖参数的那条提醒，不拦录入（总纲 3.6 `save_tax_openings`） |
| `snapshot.rs` | `pub fn decode_result(json: &str) -> Result<PayLineResult, DomainError>` | 服务层读 `result_json`（WP17） |
| `payroll_run.rs` | `pub const NEGATIVE_NET_HINT: &str`（文字见 2.13） | 服务层生成"实发为负"的提醒 |
| `payroll_run.rs` | `payroll_run::tax_amounts`（签名见 1.2，定义见 2.10 第 7 步；第 2 轮修订进总纲 3.3，5.2 第 16 条）——一笔工资进个税的三项里**不含 `extra_deduction_cents`** 的部分：收入、专项扣除、手工的"其他扣除"。`amounts` 是这一笔取整之后的各项金额 | `calculate` 第 7 步；服务层装配 `history` 时从已封账月份的快照取回这一笔的数（`service.md` 3.3、3.4）。两处同一个定义，不会改了一处漏一处 |

### 1.4 `DomainError.field` 的取值

服务层和界面按 `field` 把提示放到对应的位置。本分册用到的值：

| `field` | 用在哪 |
|---|---|
| 规则的键（`"pay.fixed_ratio"`，是 `RuleSpec.key`，`&'static str`） | 缺参数、参数值不对 |
| 工资项目的编码（`"attendance_deduction"`） | 这个人的某一项有问题 |
| `"standard"` | 没有现行有效的薪酬标准、各段重叠 |
| `"pay_method"` | 名单口径和薪酬标准的发法不一致 |
| `"employed"` | 不足月折算的起止日有问题 |
| `"tax"` | 个税这一步算不了 |
| `"union_fee"` | 工会经费算不了 |
| `"adjustment"` | 一次性发放、补差、税款差额这一条记录本身对不上（计税方式、名目、种类和勾选项不一致，2.10 第 7 步） |
| `"items"` | 整月的工资项目本身有问题（重复的编码、缺预置项目） |
| `"members"` | 名单里同一个人出现两次 |
| `None`（`DomainError::general`） | 金额超出系统能计算的范围、快照格式认不出 |

## 二、每个计算的步骤

### 2.1 取整位置总表

| 公式 | 中间值 | 在哪里取整、用什么方法 |
|---|---|---|
| F 固定工资、G 预发绩效（`apply_ratio`） | `Decimal`：年度薪酬 × 比例 × 分子 ÷ 分母，只做一次除法 | 最后一步四舍五入到分 |
| 固定发放额（`monthly_amount`） | `Decimal`：月金额 × 分子 ÷ 分母 | 最后一步四舍五入到分 |
| 手工项（`round_item`） | 整数分 | 按项目的取整方式：到分不动；到元、到十元按方法 |
| J、Q、S、T、V | 整数分相加减 | 不取整 |
| 折算系数 | 不单独算；分子、分母直接进上面的除法 | — |
| 个税（`tax_on_cumulative`） | `Decimal`：累计应纳税所得额 × 预扣率 − 速算扣除数 | 最后一步四舍五入到分；为负按 0 |
| 工会经费（`union_fee`） | 整数分，再乘比例成 `Decimal` | 两处：基数先按参数取整（整数分上做）；乘比例后直接按参数取整，**不先取整到分** |
| 累计减除费用 | 整数分：每月标准 × 月份数 | 不取整 |

中间值的精度：`Decimal` 有 28 位有效数字。上面每个公式在取整之前的乘法都是精确的（年薪最多 19 位、比例最多 4 位小数、天数最多 2 位，加起来不超过 25 位）；只有除法可能除不尽，所以**除法只做一次、放在最后一步**。除不尽时 rust_decimal 把商截到 28 位，这个截断不会改变取整到分的结果：商要么恰好落在半分上（这时它一定是有限小数，除得尽），要么离半分边界至少 10⁻⁴ ÷ 372 分（约 3 × 10⁻⁷ 分：分子是万分位的整数，分母不超过 12 × 31），而 28 位截断的误差不到 10⁻¹⁵ 分，推不过边界。

### 2.2 money：两个取整函数

**`decimal_to_cents(value: Decimal) -> Result<i64, MoneyError>`**（`value` 是"元"）

1. `rounded = value.round_dp_with_strategy(2, RoundingStrategy::MidpointAwayFromZero)`。
2. `rounded.checked_mul(Decimal::from(100))`；乘不上（超出 Decimal 的范围）→ `Err(MoneyError::OutOfRange)`。
3. `to_i64()` 得不到（超出整数分的范围）→ 同样 `OutOfRange`；`-0.004` 这样的数得到 0，没有负零。

这和 `parse_cents` 的后半段是同一段逻辑（`crates/hr-domain/src/money.rs:31-37`）。建议 WP3 把那几行抽成私有函数、两边共用，`parse_cents` 的行为不变（它现有的 5 个测试照旧要过）。

**`round_to_multiple(cents: i64, unit_cents: i64, method: RoundMethod) -> i64`**

- `HalfUp`：取绝对值，`q = abs / unit`、`r = abs % unit`，`2 * r >= unit` 时 `q + 1`，再套回原来的符号（`2 * r` 用 `i128` 比，免得溢出）。余数恰好是一半时进位，负数远离零：`-65_500`（−655.00 元）到十元是 `-66_000`。
- `Floor`：`cents.div_euclid(unit) * unit`（向负无穷）。
- `Ceil`：`-((-cents).div_euclid(unit)) * unit`（向正无穷）。
- `unit_cents = 1` 时三种方法都原样返回。`unit_cents <= 0` 是调用处的错（调用处只会传 1、100、1000）：原样返回，调试版里 `debug_assert!` 失败。

**负数的约定**（总纲 WP3 要本分册定并在测试里盯住）：四舍五入远离零；向下是负无穷方向；向上是正无穷方向。金额非负时，"向下"就是平时说的"舍去角分"、"向上"就是"见角进元"；金额为负时只有工会经费的基数会碰到（税后工资为负，2.13）。

### 2.3 pay_rule：参数的登记、校验和按月份取值

**清单 `RULES`**：16 个键，和总纲 3.5 一致。工资规则 13 个按**工资月份**取值（`pay.fixed_ratio`、`pay.performance_ratio`、`pay.advance_ratio`、`pay.union_ratio`、`pay.union_base`、`pay.union_round_base`、`pay.union_round_fee`、`pay.proration_basis`、`pay.month_paid_days`、`pay.holidays`、`pay.pay_day`、`pay.pay_month_lag`、`pay.close_change_ratio`——最后这个是修订版新增的，封账确认框里"变化大"的阈值）；个税参数 3 个按**税款所属期**取值（`tax.basic_deduction`、`tax.withholding_table`、`tax.deduction_standards`）。不能一律按税款所属期取：次月发放的单位，1 月发出去的 12 月工资表如果按税款所属期取工资规则，每年 1 月都会用上一月才生效的新比例（二期方案 5.8）。

**`parse_ratio(text)`**：`Decimal::from_str_exact(text.trim())`；不是数、小于 0、大于 1、`normalize()` 之后小数位多于 4 位，都是 `DomainError`（文字"要写成 0 到 1 之间的数，最多 4 位小数，例如 0.40"）。上限 1 是本分册定的（总纲 3.5 把"比例的上限"留给领域分册；修订版对 `pay.close_change_ratio` 也写了"在 0 和 1 之间"）：五个比例都是"占年薪的比例""占基数的比例"或"变化的比例"，没有超过 100% 的道理。`0.40000` 先规范化再数小数位，按 4 位以内接受。科学记数法的写法（`1e-2`）`from_str_exact` 认不认**未核实**，本分册不写这种用例。

**`parse_rounding(text)`**：去掉首尾空白后只认七个写法：`cent`、`yuan:half_up`、`yuan:floor`、`yuan:ceil`、`ten_yuan:half_up`、`ten_yuan:floor`、`ten_yuan:ceil`（就是 `Rounding::as_str` 的那七个）；别的一律 `DomainError`。它不像别的 `parse` 那样兜底：这是使用者正在填的值，填错了要当场告诉他。

**`validate_rule(key, value)`**：键没登记 → `DomainError::general("没有名为「…」的工资规则参数")`。值先去掉首尾空白，再按种类：

| 种类 | 键 | 规则 |
|---|---|---|
| 比例 | 五个比例（四个发薪、工会经费的，加 `pay.close_change_ratio`） | `parse_ratio`；空白不行 |
| 数值 | `pay.pay_day` | 整数，1～31 |
| 数值 | `pay.pay_month_lag` | 整数，0 或 1 |
| 数值 | `pay.month_paid_days` | `Decimal`，大于 0、不超过 31、最多 4 位小数（月计薪天数不会超过任何一个月的天数） |
| 金额 | `tax.basic_deduction` | `money::parse_cents` 认得、不是空白、不小于 0 |
| 选择 | `pay.union_base`、`pay.proration_basis` | 必须是清单里的编码 |
| 取整方式 | `pay.union_round_base`、`pay.union_round_fee` | `parse_rounding` |
| 结构化 | `tax.withholding_table`、`tax.deduction_standards`、`pay.holidays` | 调对应的 `parse_*`，认不出就 `Err`（见下） |

出错的文字带上键的名称，例如"「月计薪天数」要大于 0、不超过 31"。

**结构化参数的写法**（都存 JSON 文本；金额写成元的十进制文本，不写成 JSON 数字——JSON 数字是浮点，红线 6）。三个键的 `validate_rule` 就是调对应的 `parse_*`；"值文本 → 行"用 `parse_*`，"行 → 值文本"用 `format_*`（总纲 3.3 修订版）。工资规则页面的结构化编辑器和历史版本对话框（WP31）只调这六个函数，不自己拼 JSON：

| 键 | 值文本的样子 | `parse_*` 认什么 | `format_*` 写出什么 |
|---|---|---|---|
| `tax.withholding_table` | 数组，每一级 `{"up_to":"36000.00","rate":"0.03","quick_deduction":"0.00"}` | 至少一级；`up_to` 只有最后一级可以是 `null`，其余是金额、都大于 0、严格递增；`rate` 按 `parse_ratio`；`quick_deduction` 是金额、不小于 0 | 同样的形状；金额写成固定两位小数的元，`rate` 写成最简的十进制文本（`0.03`、`0.1`），最后一级的 `up_to` 是 `null` |
| `tax.deduction_standards` | 数组，每一行 `{"kind":"child_education","monthly":"2000.00","note":"每个子女每月"}` | `kind` 不能空、不能重复；`monthly` 是金额、不小于 0，可以是 `null`（没有每月的标准，比如大病医疗）；`note` 可以空 | 同样的形状；`monthly` 是 `null` 或固定两位小数的元 |
| `pay.holidays` | 日期数组 `["2027-01-01","2027-02-06"]` | 每一项必须是 `YYYY-MM-DD`：`Date::strptime("%Y-%m-%d", 文本)` 认出来之后，再要求 `crate::dates::format_day` 写回去和原文一样，所以 `2027-2-6`、`20270206` 都不认（和 `PayMonth::parse` 同一个理由，1.2 节；`parse_day` 太宽，`crates/hr-domain/src/dates.rs:112-139`）；顺序不限、重复可以——**解析的结果从小到大、去过重**；空数组 `[]` 合法 | `YYYY-MM-DD` 数组（传进来的行本来就有序、去过重） |

- `parse_*` 的错都带键的名称，哪一行哪一项不对就点名："「预扣率表」的第 2 级上限不大于前一级"、"「专项附加扣除参考标准」里「子女教育」出现了两次"、"「法定节假日」的「2027-02-30」认不出是日期"；根本不是 JSON、形状不对（少了一项、多了不认识的键——行的结构体带 `#[serde(deny_unknown_fields)]`，金额和日期的栏位一律是字符串）→ "「…」的格式不对：…"。金额一栏在 JSON 里**只认十进制文本**，写成 JSON 数字（`"up_to":36000`）算格式不对，不替它转。
- `parse_*(format_*(行))` 一定等于原来的行，4.3 有测试盯着；反过来 `format_*(parse_*(文本))` 的意思和原来一样，字面可以不同（`0.10` 写回是 `0.1`，乱序、带重复的节假日写回是有序、去过重的）。`format_*` 自己不校验，传进来的行是编辑器校验过的。
- `tax.deduction_standards` 只给录入时提示用，**不是上限**（总纲 3.5）。

**参考值 `default_value`**：总纲 3.5 的"参考值"一栏。预扣率表和专项附加扣除标准的参考 JSON 写在 `pay_rule.rs` 的常量里，内容照二期方案 5.4 的两张表（预扣率表一的七级：36,000 元以内 3%、144,000 元 10% 速算扣除数 2,520.00 元、300,000 元 20% / 16,920.00 元、420,000 元 25% / 31,920.00 元、660,000 元 30% / 52,920.00 元、960,000 元 35% / 85,920.00 元、以上 45% / 181,920.00 元）。它们只给"填入"按钮用，正式库里由使用者核对后保存（总纲 1.5 第 1 条）；政策类数值的现行有效性没有重新核对。

**`effective(rules, key, month)`**：在 `rule_key == key`、没有作废、`effective_from <= month` 的记录里取 `effective_from` 最大的一条；生效月份相同（库里不该有）时取 `id` 大的，结果才是确定的。一条都没有（包括键没登记过）→ `None`。作废的版本跳过——作废一版之后取值回到前一版。

**`resolve(rules, month, tax_period)`**

1. 按 `RULES` 的顺序取"计算要用"的 13 个键——`PayRuleSet` 的每个字段一个（`pay.close_change_ratio` 在内，修订版新增）。`pay.pay_day`、`pay.pay_month_lag`、`tax.deduction_standards` 不在其中。每个键按自己的归期取版本：按工资月份的用 `month.0`，按税款所属期的用 `tax_period.0`。
2. 取到版本先 `validate_rule(key, value_text)`，不过 → `Err(DomainError::new(key, "「{名称}」的值「{值}」不对：{校验的文字}"))`。
3. 缺版本时分四种情况——前两种是总纲 3.3 写明的例外，都不该拦住算工资：
   - `pay.holidays` 没有版本 → 当空清单（空清单是合法的值，没有东西可"填入"；5.2 第 13 条）。
   - `pay.close_change_ratio` 没有版本 → 取参考值：`parse_ratio(default_value(key))`，现值 `0.10`（总纲 3.3 第 2 轮修订、8.7 意见 3；5.2 第 15 条）。它只给 `close_check` 标黄用，`calculate` 不读它，所以正式库的使用者没点"填入"也照样算工资、能封账；`close_check` 用的阈值就取自同一个月 `resolve` 的结果，不另取。
   - `pay.month_paid_days` 只在 `pay.proration_basis` 是 `paid_days` 时才要；是 `calendar_days` 时没有它也行，`ProrationRule.month_paid_days` 填 `Decimal::ZERO`（不会被读）。
   - 其余的键缺了 → `Err(DomainError::new(key, "还没有设置「{名称}」，请到工资规则里填入并核对"))`。同时缺几项时只报 `RULES` 顺序里的第一项。
4. 解析成数，装成 `PayRuleSet`：三个比例；`union_fee`（比例、基数、两步取整）；`proration`（折算方式、月计薪天数）；`holidays`（那一版的清单，`parse_holidays` 已经去过重、从小到大）；`tax`（每月减除费用标准，单位是分；预扣率表）；`close_change_ratio`（有版本按版本，没有就是上面取的参考值）。

**`resolved_versions(rules, month, tax_period)`**：和 `resolve` 取的是同一批版本，返回"键 → (生效月份, 值文本)"的 `BTreeMap`；缺参数、参数值不对时和 `resolve` 报同一个错。**缺省取参考值的两个键——`pay.holidays`（当空清单）、`pay.close_change_ratio`（取参考值）——在没有任何版本时不在返回的表里**（总纲 3.3）：表里只有库里真有的版本，版本齐全时是 13 项。实现上两个函数共用同一段"按归期取版本并校验"的代码，免得两边取的批次不一样。服务层每次重算（`calculate_payroll`）把它写进 `pay_period.rule_versions_json`（总纲 3.6）。

**`resolve_payday(rules, month)`**：两条都按工资月份取版本。都没有 → `Ok(None)`（发薪日还没定，使用者直接填日期）；只有一条 → `Err`："「几号发工资」和「发的是哪个月的工资」要一起设置，请到工资规则里填入并核对"；都有 → 各自 `validate_rule`，解析成 `PaydayRule`。

**`default_pay_date(rule, month)`**

1. `rule` 是 `None` → `None`。
2. 发放的月份：`lag_months = 0` 就是 `month`，`= 1` 是 `month.next()`；`next()` 是 `None`（年份到头）→ `None`。
3. 日 = `min(rule.day, 那个月的天数)`。31 在二月就是 28 或 29——"31 表示月末"靠这一步自然成立，不用特判。
4. `Date::new` 不成立 → `None`。

不做"遇到周末、节假日提前或推迟"的调整：计划发放日期带出来之后由使用者改（二期方案 5.4、问题 22）。

### 2.4 payroll：薪酬标准

**`check_segments(segments)`**（保存薪酬标准时由服务层调用；`segments` 可以混着几个人的）

1. 只看没有作废的段。
2. 每一段：`amount_cents < 0` → `Err`（"自 2027-03 起的那一段薪酬标准不能是负数"）；`effective_to` 早于 `effective_from` → `Err`（"…的截止月份（2027-01）早于生效月份"）。
3. 同一个人的任意两段，`[from_a, to_a]` 和 `[from_b, to_b]`（截止为空当作无穷远）满足 `from_a <= to_b && from_b <= to_a` 就是重叠 → `Err`（"自 2027-01 起和自 2027-03 起的两段薪酬标准时间上重叠"）。`field` 都是 `"standard"`。

发法不同的两段也不能重叠：同一个人在同一个月只能按一种发法。

**`standard_for(segments, method, month)`**（`segments` 是**同一个人**的各段，由服务层在装配输入时调用，结果放进 `EmployeePayInput.standard`）

1. 候选 = 没有作废、`effective_from <= month`、截止为空或不早于 `month` 的段。整月生效：生效月份的 1 日起、截止月份的最后一天止（二期方案 5.3"调薪按整月生效"）。
2. 候选有两段及以上 → `Err`（重叠）。
3. 没有 → `Ok(None)`。
4. 有一段、但它的发法和 `method` 不一样 → `Err(DomainError::new("pay_method", "这个月的名单口径是「…」，但现行的薪酬标准是「…」；请点「重新取名单」，或检查薪酬标准"))`。名单口径决定这个人进哪张导出表（总纲 WP37），和实际发法必须一致；两者对不上通常是薪酬标准改过之后没有重新取名单。

### 2.5 payroll：不足月折算（二期方案 5.3、问题 1）

**`paid_days(from, to, holidays) -> u32`**：从 `from` 到 `to`（两头都算）逐天数，周一到周五（`weekday().to_monday_zero_offset() < 5`）或者这一天在 `holidays` 里，就计 1 天。`from` 晚于 `to` → 0。清单不用有序；落在起止日之外的日子自然不计。周五已经在工作日里，列进清单不会多算；周末列进清单才多算一天。

这就是"在职计薪天数 = 在职期间的工作日加法定节假日（不含休息日）"。月计薪天数 21.75 本身就是把全部周末当休息日算的，所以**周末补班日不计入**（它不是周一到周五，也不在清单里）；调休放假的周末要计入，就把那天列进清单。

**`proration(employed_from, employed_to, rule, holidays) -> Result<Option<DayCount>, DomainError>`**

1. `from > to` → `Err`（`field` = `"employed"`，"在职起始日（2027-03-20）晚于截止日（2027-03-15），算不了折算系数"）。
2. 两天不在同一个月 → `Err`（"在职的起止日（2027-02-27、2027-03-05）不在同一个月，算不了折算系数"）。
3. 整月——`from` 是当月 1 日、`to` 是当月最后一天（月份按 `from` 算）→ `Ok(None)`。
4. 不是整月，按折算方式：
   - `PaidDays`：`factor_days = paid_days(from, to, holidays)`；`basis_days = rule.month_paid_days`；`basis_days <= 0` → `Err`（`field` = `"pay.month_paid_days"`，"月计薪天数没有设置或不大于 0，请到工资规则里填入并核对"）。
   - `CalendarDays`：`factor_days` = 从 `from` 到 `to` 的日历天数（`days_between(from, to) + 1`）；`basis_days` = 当月的日历天数。
5. `Ok(Some(DayCount { factor_days, basis_days }))`。

折算系数本身不在这里算：分子、分母原样交给 `apply_ratio` / `monthly_amount`，在各自的公式里做那唯一的一次除法（2.6）。在职计薪天数是 0（只在职了一个周末）不是错，发薪项算出来是 0。

`employed_to` 怎么来：离职的人取离职日期的**前一天**——一期"离开当天不算在职"（`crates/hr-domain/src/employment.rs:56-65`）；由服务层装配时换算。

### 2.6 payroll：年薪制和固定月金额（二期方案 5.3）

**`apply_ratio(annual_cents, ratio, days) -> Result<i64, DomainError>`**

1. `annual_cents < 0` → `Err`（"年度薪酬不能是负数"）；`ratio < 0` → `Err`。
2. 分子 = `Decimal(annual_cents) × ratio`，精确。
3. `days` 是 `Some`：分子再乘 `factor_days`，分母 = `12 × basis_days`。`days` 是 `None`：分母 = `12`。
4. 商 = 分子 ÷ 分母，整个公式里唯一的一次除法。
5. `money::decimal_to_cents(商 ÷ 100)`：先把"分"换成"元"再四舍五入到分。溢出 → `DomainError::general("金额超出系统能计算的范围")`。

固定工资传 `pay.fixed_ratio`（参考值 0.40）：年度薪酬 180,000.00 × 0.40 ÷ 12 = 6,000.00。预发绩效传"绩效比例 × 预发比例"（参考值 0.60 × 0.30）：两个比例先在 `Decimal` 里精确相乘，只乘一次再进来；180,000.00 × 0.18 ÷ 12 = 2,700.00。

先乘后除、只除一次，不是先算出整月的数再乘系数：180,000.00 × 0.40 × 13 ÷ (12 × 21.75) = 3,586.21，和"6,000.00 × 13 ÷ 21.75"在取整前是同一个数，但后者多一次除法、多一次截断，没有好处。

**`monthly_amount(monthly_cents, days)`**：分子 = `Decimal(monthly_cents) × factor_days`，分母 = `basis_days`（不乘 12），其余同上。`days` 是 `None` 就原样返回。固定月金额 3,000.00、在职 13 个计薪日：3,000.00 × 13 ÷ 21.75 = 1,793.10。

### 2.7 payroll：工会经费（二期方案 5.3、问题 11）

**`union_fee(base_cents, rule) -> Result<i64, DomainError>`**

1. `rule.ratio < 0` → `Err`（`field` = `"union_fee"`）。
2. 基数 = `money::round_to_multiple(base_cents, rule.round_base 的单位, rule.round_base 的方法)`。默认基数取整到十元、四舍五入。这是全部公式里唯一一处"先取整再乘"：基数先按参数取整，再乘比例。
3. 乘积 = `Decimal(基数) × rule.ratio`，单位还是分；基数是整数、比例最多 4 位小数，这一步精确。
4. 按 `rule.round_fee` 取整到元或十元：**直接对乘积做，不先取整到分**。私有函数 `round_decimal_to_multiple(product, unit_cents, method)`：`q = product ÷ Decimal(unit_cents)`（只是挪小数点，精确）；`HalfUp` 用 `q.round_dp_with_strategy(0, MidpointAwayFromZero)`，`Floor` 用 `q.floor()`，`Ceil` 用 `q.ceil()`；乘回单位、转成 `i64`，溢出 → `Err`。

为什么不先取整到分：现行表和 Excel 的 `ROUND` 都没有这一步。比例 0.005、基数取整到十元时两种做法结果一样（乘积一定是 0.05 元的整数倍）；比例的小数位一多就可能差 1 元——比例 0.0055、基数 8,090.00 元，乘积 44.495 元，直接取整到元是 44.00，先取整到分（44.50）再到元是 45.00。

默认参数下的两个数：税后工资 8,854.32 → 基数取整到十元 8,850.00 → × 0.5% = 44.25 → 到元 44.00；税后工资 8,895.00 → 8,900.00 → 44.50 → 45.00（恰好一半，进位）。

**基数不大于 0 时经费是 0**（使用者 2026-12-26 答复"负数时按 0"）：税后工资为负的人不收工会经费，经费不再出现负数。这样实发为负的行，负数全部出在工资项目本身（考勤扣款、社保个人部分），好按 2.13 分原因处理。在这之前（第 1 步做完到 2026-12-26）是照公式算负的基数：四舍五入远离零、向下是负无穷方向，税后工资 −655.00 的基数是 −660.00，经费 −3.30 → −3.00——那是现行表公式的原样，曾列在 5.1 第 4 条待使用者确认。

### 2.8 payroll：手工项的取整

**`round_item(cents, rounding) -> i64`**：`Cent` 原样返回；`Yuan(m)` 是 `money::round_to_multiple(cents, 100, m)`；`TenYuan(m)` 是 `money::round_to_multiple(cents, 1000, m)`。

手工项的取整发生在录入的数进入计算之前（总纲第 4 步），之后的合计都用取整后的数。默认只有公积金是"到元、四舍五入"（待问题 5 答复，总纲 1.4 第 5 条）：录 1,234.56 元，算的时候是 1,235.00。

### 2.9 tax：个税累计预扣法（二期方案 5.4）

公式出自国家税务总局公告 2018 年第 61 号第六条（二期方案 5.4 核过）：

- 累计预扣预缴应纳税所得额 = 累计收入 − 累计免税收入 − 累计减除费用 − 累计专项扣除 − 累计专项附加扣除 − 累计依法确定的其他扣除
- 本期应预扣预缴税额 =（累计预扣预缴应纳税所得额 × 预扣率 − 速算扣除数）− 累计减免税额 − 累计已预扣预缴税额
- 本期应预扣预缴税额为负时，本期暂不扣、也不退；纳税年度终了后余额仍为负的，由员工办理综合所得年度汇算清缴，多退少补。
- 累计减除费用按每月 5000 元乘以本人当年截至本月在本单位的任职受雇月份数计算。

累计免税收入、累计减免税额第 1 步没有数据，公式里不含这两项。"累计收入不超过 6 万元时暂不预扣"的简化规定第 1 步不做（二期方案 5.4）。**累计按税款所属期归期**，不按工资月份（二期方案 5.4"按哪个月累计"）；下面说的"以前各期"都是同一个纳税年度里税款所属期在本期之前的各期。

**`tax_on_cumulative(taxable_cents, table) -> Result<i64, DomainError>`**

1. `table.brackets` 为空 → `Err`（`field` = `"tax.withholding_table"`，"预扣率表是空的，请到工资规则里填入并核对"）。
2. `taxable_cents <= 0` → `Ok(0)`。累计应纳税所得额为负时不扣税。
3. 找级：按 `brackets` 的顺序，第一级满足"`up_to_cents` 是 `None`，或者 `taxable_cents <= up_to_cents`"的。上限**含**边界：累计 36,000.00 元落在第一级（"不超过 36,000 元"），36,000.01 元落在第二级。
4. 税 = `Decimal(taxable_cents) × rate − Decimal(quick_deduction_cents)`，单位是分，两步都精确。
5. `money::decimal_to_cents(税 ÷ 100)`：四舍五入到分；小于 0 按 0（只在表的边界附近、速算扣除数比乘积大时出现）。

税额取整到分、五也进位是默认口径：公告没有写取整办法，扣缴端四舍五入还是别的，启用后头一两个月并行核对时确认（二期方案 5.4、第 8 章）。

**`tax_for_period(history, current, already_withheld_cents, claims_month, params) -> Result<TaxResult, DomainError>`**

1. 检查：`already_withheld_cents < 0` → `Err`（"同一期里别的工资月份已计提的税额不能是负数"）；`history.tax_paid_cents < 0` → `Err`。`field` 都是 `"tax"`。
2. 累计收入 = `history.income_cents + current.income_cents`；累计专项扣除 = 两边的专项扣除相加；累计专项附加扣除和其他扣除 = 两边的相加。都用 `checked_add`，溢出 → `DomainError::general("金额超出系统能计算的范围")`。
3. 任职受雇月份数 = `history.months_employed + (claims_month ? 1 : 0)`。超过 12 → `Err`（"任职受雇月份数（13）超过 12，请检查期初累计数"）。
4. 累计减除费用 = `params.basic_deduction_cents × 任职受雇月份数`（整数分，不取整）。
5. 累计应纳税所得额 = 累计收入 − 累计专项扣除 − 累计专项附加扣除和其他扣除 − 累计减除费用（整数分，不取整；可以是负数，原样放进 `TaxResult.taxable_cents`，核对时显示"累计应纳税所得额 −456.00"）。
6. `period_tax_cents = max(0, tax_on_cumulative(累计应纳税所得额) − history.tax_paid_cents)`。这是"这一期各笔合在一起"的税额：按累计法算出来的税，减掉以前各期已经扣过的。
7. `this_tax_cents = max(0, period_tax_cents − already_withheld_cents)`。这是本笔的税；本笔的税不会是负数。
8. `cumulative = TaxHistory { 累计收入, 累计专项扣除, 累计专项附加扣除和其他扣除, tax_paid_cents: history.tax_paid_cents + already_withheld_cents + this_tax_cents, months_employed }`。累计已预扣预缴税额记**实际扣掉**的数：前一笔回扣得比合并税额还多时（第 7 步被按成 0），多扣的部分不在这里退，累计按实际扣的记，年度汇算多退少补。

**第 3 步的月份数**：月中入职的人，第一期认领一个月（"任职受雇月份数从入职那个月算起"），不是从年初数到入职月。

**例子**（金额单位元；专项扣除每月 2,156.00，专项附加扣除每月 2,000.00）：

| | 累计收入 | 累计专项扣除 | 累计专项附加扣除 | 月份数 | 累计减除费用 | 累计应纳税所得额 | 按累计法算 | 以前各期已扣 | 这一期 | 本笔 |
|---|---|---|---|---|---|---|---|---|---|---|
| 第 1 期，收入 17,600.00 | 17,600.00 | 2,156.00 | 2,000.00 | 1 | 5,000.00 | 8,444.00 | 253.32 | 0.00 | 253.32 | 253.32 |
| 第 2 期，收入 17,600.00 | 35,200.00 | 4,312.00 | 4,000.00 | 2 | 10,000.00 | 16,888.00 | 506.64 | 253.32 | 253.32 | 253.32 |
| 第 3 期，收入 17,600.00 | 52,800.00 | 6,468.00 | 6,000.00 | 3 | 15,000.00 | 25,332.00 | 759.96 | 506.64 | 253.32 | 253.32 |
| 第 4 期，收入 19,824.00 | 72,624.00 | 8,624.00 | 8,000.00 | 4 | 20,000.00 | 36,000.00 | 1,080.00（3%） | 759.96 | 320.04 | 320.04 |
| 同上，收入多 0.01 | 72,624.01 | 8,624.00 | 8,000.00 | 4 | 20,000.00 | 36,000.01 | 1,080.00（10% − 2,520.00） | 759.96 | 320.04 | 320.04 |
| 同上，收入多 1.00 | 72,625.00 | 8,624.00 | 8,000.00 | 4 | 20,000.00 | 36,001.00 | 1,080.10 | 759.96 | 320.14 | 320.14 |

第四期是税率档的分界点：累计 36,000.00 元按 3% 是 1,080.00 元；多 1 分钱换到第二级，10% 减速算扣除数 2,520.00 元还是 1,080.00 元（速算扣除数就是为这个连续性设计的）；多 1 元才是 1,080.10 元。

**同一税款所属期发了几笔**（二期方案 5.4"同一个税款所属期发了两笔"、第 9 章）。税款所属期按"年-月"归并，同一期的几笔合并计算。每调用一次 `tax_for_period` 算的是"这一期到本笔为止"的累计，所以三个参数这样传：

| | 第一笔（认领这一期） | 之后的各笔 |
|---|---|---|
| `history` | 以前各期的累计（不含本期） | 同左，**但 `months_employed` 要加上本期已经被认领的月份数** |
| `current` | 本笔的三项 | 本笔的三项 + 同一期里前面各笔的三项（`EmployeePayInput.tax.sibling`） |
| `already_withheld_cents` | 0 | 同一期里前面各笔生效的 R 之和（含按扣缴端的数改过的，扣掉了税款差额；不计发的笔是 0） |
| `claims_month` | `true`；本笔的 `extra_deduction_cents` = 本期的应扣月合计（`service.md` 3.4 第 6 步） | `false`；本笔的 `extra_deduction_cents` = max(0, 本期应扣月合计 − X)，X = 同期前几笔里这个人**计发**的那些笔快照输入里 `tax.extra_deduction_cents` 之和。前几笔已经认领的不重复认领；**前几笔封账之后才登记、起始月落在本期的扣除记录，由本笔补认领**；**不计发的笔按 0 计、不算"认领过"**——它的快照输入里这一项本来就是 0（服务层把不计发的人 `tax` 整个装配成零，1.2 节 `EmployeeTaxContext` 的注释）。前几笔认全了就是 0（总纲 3.3 `extra_deduction_cents` 的注释，第 2 轮修订） |

- **减除费用每期只计一次**：第一笔认领一个月（`claims_month = true`），后面的笔 `claims_month = false`，第 3 步不再加。
- **专项扣除按这一期实际代扣的合计**：几份工资表各自的代扣数都进 `current`。少算一份，这一期每人多扣"适用税率 × 一个月社保"那么多个税，全年的累计数都差这一块。
- **扣除额一期只认领一次，少认领的由后一笔补上**：同一期的合计 `current.extra_deduction_cents` = 各笔手工的"其他扣除" + 各笔认领的数；各笔认领的数加起来恰好是本期的应扣月合计（多了不认、少了后一笔补）。
- **第二笔的税 = 把两笔合在一起按累计法算出的税额 − 第一笔已计的税额**：第 6 步先减以前各期的，第 7 步再减这一期里前面各笔的。

例子：同一期发两份，每份的收入 17,600.00、专项扣除 2,156.00，第一笔认领专项附加扣除 2,000.00。

| | `history` | `current` | `already_withheld` | `claims_month` | 累计应纳税所得额 | 这一期 | 本笔 |
|---|---|---|---|---|---|---|---|
| 第一笔 | 全零 | (17,600.00, 2,156.00, 2,000.00) | 0.00 | true | 8,444.00 | 253.32 | 253.32 |
| 第二笔 | 收入、扣除、税额为 0，**月份数 1** | (35,200.00, 4,312.00, 2,000.00) | 253.32 | false | 23,888.00 | 716.64 | 463.32 |

两笔合计 716.64。算错的几种样子：专项扣除只算一份 → 第二笔 528.00；减除费用算两次（第二笔的月份数是 2）→ 313.32；漏了本期那一个月（第二笔的月份数还是 0）→ 613.32；各算各的 → 253.32。

换个顺序——2,000.00 的扣除记录在第一笔封账之后才登记、起始月落在本期：第一笔认领不到，`current` 的其他扣除是 0.00，累计应纳税所得额 10,444.00，本笔 313.32；第二笔的 `sibling` 是 (17,600.00, 2,156.00, 0.00)、`already_withheld` 313.32、`extra_deduction_cents` 2,000.00（补认领），`current` 的其他扣除仍是 2,000.00，累计应纳税所得额 23,888.00，这一期 716.64，本笔 403.32。两笔合计还是 716.64，少扣的在这一期补回来了。

前一笔不计发时也一样：它的 `sibling` 是 (0.00, 0.00, 0.00)、`already_withheld` 0.00，本期那一个月已经由服务层数进 `history.months_employed`（是 1）；本笔虽然 `claims_month = false`，`extra_deduction_cents` 仍是本期的应扣月合计 2,000.00——前一笔没有真的认领，不算"认领过"。`current` 和单独发的第一笔一模一样，本笔 253.32。

`history` 的三项不含同期的前几笔、`months_employed` 含本期那一个月：这是总纲 3.3 修订版对 `TaxHistory` 的注释（原来写"截至上一期（不含本期）"，照字面传第二笔会少一个月的减除费用；本分册第一版提出，8.3 第 5 条采纳）。服务层装配 `history` 时照此办理（3.1 第 5 条）。

**跨年**：每个纳税年度的第一个税款所属期，累计重新起算——`history` 全零、月份数从 1 开始。次月发放的单位，12 月工资次年 1 月发放，税款所属期是下一年的 1 月，它就是新一年第一个税款所属期，不带上一年 12 月的累计；减除费用也是一个月的（二期方案 5.4"跨年"、第 9 章"发薪日期和税款所属期没问清"）。这道保证在服务层装配 `history` 的那一步（3.1 节），`calculate` 里另有一道防呆检查（2.10 第 7 步）。

**年中启用、期初累计数**：见 3.1 节。

### 2.10 payroll_run：整月计算 `calculate`（二期方案 5.3 的那条线）

`calculate(input) -> Result<PeriodOutput, DomainError>`。先做整月的检查（不过就返回 `Err`），再对 `input.employees` 里的每个人按顺序算一行；一个人算不出来只影响他自己（`problems`），返回的 `lines` 和输入一一对应。

**整月的检查**（这些是数据本身坏了，不是某一个人的问题）：

1. `items` 里编码重复 → `Err`（`field` = `"items"`，"工资项目里有两个项目的编码都是「gross_pay」"）。
2. 十个公式槽各恰好有一个**启用**的项目 → 否则 `Err`（"工资项目里缺少公式为「应发工资」的那一项（预置项目不能停用），请重启程序或到工资规则里检查"）。预置项目随启动补齐、带公式的不能停用（总纲 1.5 第 2 条、3.1.1），这里只是防呆。
3. `employees` 里 `employee_id` 重复 → `Err`（`field` = `"members"`，"名单里同一个人（工号 T0002）出现了两次"）。
4. `rules = pay_rule::resolve(&input.rules, input.month, input.tax_period)?`——缺参数、参数值不对的 `Err` 原样往上抛。

**一个人的各步**。后面的步骤只用得到前面的结果；每一步的检查按顺序做，第一条不过的就是这个人的问题（`PayProblem`），这一行变成"出错的行"：`included` 照输入、`amounts` 和 `overrides` 为空、`net_cents = None`。

*第 1 步　不计发的人*。`included = false` → `amounts`、`overrides` 为空，`net_cents = None`，`texts` 原样带回；后面的步骤都跳过（他的 `tax` 由服务层装配成零，`tax_amounts` 对他三项也是 0，3.1 节），也不进合计（二期方案 6.3）。

*第 2 步　薪酬标准*。现行的一段由服务层用 `payroll::standard_for` 选好，放在 `EmployeePayInput.standard` 里。它是 `None` → 问题"没有现行有效的薪酬标准，请到「薪酬标准」里给这个人登记"（`field` = `"standard"`）。年薪制：`amounts["annual_salary"] = standard.amount_cents`（E 列；不足月的月份也显示整年的数）。固定月金额：没有年度薪酬这一格（`amounts` 里不放 `annual_salary`，导出的 E 列留空）。

*第 3 步　折算系数和发薪项*。`employed` 是 `Some((from, to))` → `days = payroll::proration(from, to, &rules.proration, &rules.holidays)?`；是 `None` → `days = None`。

- 年薪制：`fixed_wage = apply_ratio(amount, rules.fixed_ratio, days)`；`advance_performance = apply_ratio(amount, rules.performance_ratio × rules.advance_ratio, days)`。
- 固定月金额：`fixed_amount = monthly_amount(amount, days)`。只有这一项发薪项，没有固定工资和预发绩效（在岗的人这一格是空的，二期方案 5.2）。

*第 4 步　手工项*。遍历 `items` 里来源是手工、状态是启用的金额项（发放项、扣款项）：

- `manual` 里没有这个编码、或者值是 `None` → 这一格留空：`amounts` 里不放它，合计里按 0。
- 有值 `c`：先看符号——发放项 `c < 0` → 问题"「驻村补贴」是发放项，请填 0 或正数；要扣钱请用扣款项"；扣款项 `c < 0` → 问题"「考勤扣款」是扣款项，请填正数（系统会从应发里减去）"（默认口径问题 4）。`field` 是项目的编码。
- 然后 `amounts[编码] = round_item(c, item.rounding)`。取整只在这里做一次，之后都用取整后的数。

文字项：`texts` 里编码是启用的文字项的，原样放进行的 `texts`。`manual` 里出现的不是手工项的编码一律忽略（被按扣缴端改过的 R 走 `overrides`，不走 `manual`）。

*第 5 步　应发工资 J*（`gross_pay`）。

J = Σ 计入应发的发放项 − Σ 计入应发的扣款项 + Σ 勾了"计入应发"的调整记录（带符号；税款差额和不计税的记录按规矩不勾它，见第 7 步的防呆）。

发放项 = 固定工资、预发绩效、固定发放额这三个公式的发放项（按它们自己的"是否计入应发"属性）+ 手工的发放项；扣款项 = 手工的扣款项（按属性）。默认属性下就是 F + G + I − H：驻村补贴计入应发（问题 3）、考勤扣款填正数从应发里减（问题 4）。一次性发放和补发补扣默认不计入应发（二期方案 5.3、5.6），所以默认的 J 里没有它们。整数分相加减（`checked_add` / `checked_sub`，溢出 → 这个人的问题"金额超出系统能计算的范围"）。

*第 6 步　代扣代缴社保公积金合计 Q*（`social_total`）。Q = Σ 勾了"计入社保合计"的手工扣款项。默认是 K + L + M + N + O + 大病 + P——"其他单位代缴"的两项也进 Q。

*第 7 步　个税 R*（`income_tax`）。

1. 名下的调整记录逐条防呆（保存时服务层已经拦过，`service.md` 4.6；这里防的是坏快照和坏数据。`field` 都是 `"adjustment"`）：
   - `tax_method = separate` → 问题"「单独计税」第 1 步还没有做：请把这笔一次性发放的计税方式改成「并入当月」或「不计税」"（2.12）。
   - `kind = tax_difference` 而 `tax_method` 不是 `none`，或者勾了 `in_gross`、`in_union_base` → 问题"税款差额只能是不计税、不计入应发、不计入工会经费基数（它只进实发工资），请作废后重新登记"。
   - 别的不计税记录勾了 `in_gross` 或 `in_union_base` → 问题"不计税的发放不能勾「计入应发」或「计入工会经费基数」，请修改这笔记录"。
   - `tax_method = none` 而 `category` 是 `None` → 问题"不计税的发放要选一个名目，请修改这笔记录"。
2. 本笔的三项（整数分）由 `tax_amounts(&input.items, &emp.adjustments, &amounts)` 算（1.3 节；服务层装配 `history` 时从已封账月份的快照取回这一笔的数也调它，两处同一个定义）：
   - 收入 = J + Σ 不计入应发、计税属性是"计入应税收入"的手工发放项 + Σ 并入当月**且不计入应发**的调整（带符号）。勾了"计入应发"的调整已经在 J 里，这里不再加——再加就重复计税（总纲 3.3 第 7 步，修订版）。不计税的调整和税款差额不进来。
   - 专项扣除 = Σ 计税属性是"税前扣除的三险一金"的手工扣款项（不管在不在 Q 里）。默认是 K + M + O + 大病 + P；"其他单位代缴"的 L、N 的属性是"与计税无关"，不进来（问题 6）。
   - 手工的其他扣除 = Σ 计税属性是"其他扣除"的手工扣款项。
   然后 `current.extra_deduction_cents` 再加上 `tax.extra_deduction_cents`——本笔认领的专项附加扣除和其他扣除。服务层装配它：认领本期月份时就是本期的应扣月合计；不认领时是"应扣月合计 − 同期前几笔快照里认领的数之和"，前几笔封账之后才登记的扣除由本笔补认领（2.9）。
3. 同一期多笔：三项各自加上 `tax.sibling` 的三项（`sibling` 是 `None` 就不加）→ `current`（2.9）。
4. `input.tax_period` 是本纳税年度第一期（`is_first_of_year()`）而 `tax.history` 不是全零 → 问题"税款所属期 2027-01 是本纳税年度的第一期，累计数应当从零起算；请检查期初累计数是不是录到了这一年"（`field` = `"tax"`）。这是防呆：正常情况下服务层装配出来的 `history` 就是全零。
5. `tax.claims_month` 是 `false` 而 `tax.sibling` 是 `None` → 问题"这一笔没有认领本期的减除费用，但同一税款所属期里没有别的工资月份；请重新取名单或检查这个月份的税款所属期"。
6. `result = tax::tax_for_period(&tax.history, &current, tax.already_withheld_cents, tax.claims_month, &rules.tax)?`；R = `result.this_tax_cents`。
7. 被按扣缴端的数改过：`EmployeePayInput.overrides` 里有 `income_tax` → R 改成那个数，这一行的 `overrides` 是 `["income_tax"]`。系统数照上面算（算不出来照样进 `problems`），只是不采用；服务层把系统数留在 `pay_entry.system_cents`（二期方案 5.4"每月和扣缴端核对"）。`overrides` 里出现别的编码忽略（第 1 步只会有 R）。

`amounts["income_tax"] = R`。`tax.agent_tax_cents` 只是记在快照里，计算不用它——录入扣缴端的数是为了比对，采用要经"按扣缴端的数改 R"那一个动作。

**`tax_amounts(items, adjustments, amounts) -> Result<TaxPeriodAmounts, DomainError>`**：对一笔各项金额已经算出来的工资（第 6 步之后，或者快照里存的那一份），按上面第 2 条的定义求三项，放进 `TaxPeriodAmounts` 的三个字段（这里的 `extra_deduction_cents` 只有手工的"其他扣除"，不含认领的扣除额）。只看启用的手工项，`amounts` 里没有的编码按 0。不计发的人、算不出来的人 `amounts` 是空的，三项都是 0。整数分相加，溢出 → `DomainError::general`。

*第 8 步　扣款合计 S、税后工资 T*。S = Q + R；T = J − S。`amounts["deduction_total"] = S`，`amounts["after_tax"] = T`。

*第 9 步　工会经费 U*（`union_fee`）。

基数 = （`pay.union_base` 是 `after_tax` 时取 T，是 `gross` 时取 J）+ 勾了"是否计入工会经费基数"、但还没有包含在 T 或 J 里的手工项和调整记录：

- 不计入应发的手工发放项：加它的金额；
- 既不计入应发、又不在 Q 里（基数取 J 时只要不计入应发就行）的手工扣款项：减它的金额；
- `in_union_base = true` 而不计入应发的调整记录：加它的金额（带符号——补扣是负数，自然减基数）。它不在 S 里，对 T、J 两种基数都还没包含。

U = `payroll::union_fee(基数, &rules.union_fee)?`。预置项目的这个属性都是"否"（总纲 3.4），调整记录默认也不勾（总纲 3.1.7），所以默认基数就是 T 或 J。调整记录按 `in_union_base` 进基数、和手工项同一规则，是总纲 3.3 第 9 步修订版定的（本分册第一版指出 `AdjustmentInput` 缺这个字段，5.2 第 7 条）。

*第 10 步　实发工资 V*（`net_pay`）。

V = T − U + Σ 不计入应发的发放项 − Σ 既不计入应发、也不在 Q 里的手工扣款项 + Σ 不计入应发的调整记录（带符号，三种计税方式都一样；**税款差额也在这一步进实发**——正数是退还多扣的税款，负数是补收少扣的税款，补充口径 C）。

"发放项"包括固定工资、预发绩效、固定发放额里把"计入应发"关掉的那几个（默认都开着）。勾了"计入应发"的调整已经在 J 里，这里不再加（总纲 3.3 第 10 步修订版：只加不计入应发的，计入应发的补发才不会被加两次）。没有这些款项时就是 T − U（二期方案 5.3）。`amounts["net_pay"] = V`，`net_cents = Some(V)`。

*第 11 步　实发为负*。V < 0 **不是错**：金额照算、照存，`net_cents` 就是负数（2.13）。

**合计**。`totals`：对每个项目编码，把计发、而且算完了的行的 `amounts` 加起来（`checked_add`，溢出 → `Err`）。出错的行 `amounts` 是空的，不进合计；不计发的人不进合计。

**确定性**。`calculate` 里不读时钟、不查库、不读环境变量，容器只用 `BTreeMap` 和切片（不迭代 `HashMap`）。同一段输入算两遍，`lines`、`problems`、`totals` 逐项相同——复算靠它。

### 2.11 tax：落在同一个税款所属期的工资月份

`shared_tax_periods(periods)`：把（工资月份，税款所属期）按税款所属期分组；同一个月出现两次只算一次；每组里的月份从小到大；只留有两个月及以上的组；组按税款所属期从小到大。

例：`[(2027-01, 2027-02), (2027-02, 2027-02), (2026-12, 2027-01)]` → 一组 `{ tax_period: 2027-02, months: [2027-01, 2027-02] }`。

用它的人：服务层给页面"两个编辑中的工资月份落在同一期"的提示（总纲 3.6 `PayrollView.shared_tax_periods`），以及封账顺序的检查——同一期里排在前面的月份还没封账时不能先封后一笔（总纲补充口径 D、1.5 第 9 条；`close_check` 的第 ⑦ 条，`service.md` 4.8）。退票后单独生成的那笔代发不计税，不在合并的范围里（二期方案 5.4）。

### 2.12 一次性发放和补发补扣的三种计税方式（二期方案 5.6）

| 计税方式 | 进不进累计收入 | 进不进 J、V | 在计算里 |
|---|---|---|---|
| 并入当月 `merged` | 进：加进**实际发放当月**的税款所属期（问题 14） | 按"是否计入应发"：计入应发的进 J；不计入的只进 V | 2.10 第 5、7、10 步 |
| 单独计税 `separate` | 不进 | 按是否计入应发 | **第 1 步不做**：出现就把这一行放进 `problems` |
| 不计税 `none` | 不进；也不再算社保、工会经费 | 不进 J（不勾"计入应发"，这是保存时的规矩），进 V | 2.10 第 10 步 |
| 税款差额 `kind = tax_difference`（计税方式固定 `none`） | 不进 | 不进 J、不进工会经费基数，进 V（带符号） | 2.10 第 10 步；以后各期装配 `history` 时原月份的已预扣税额按"存下的 R − 税款差额之和"计（3.1 节） |

不计税的四种名目（退票重发、退还多扣的税款、补收少扣的税款、补扣欠扣）不是新的收入，只是现金的退还或补收：当成收入会再扣一次个税和工会经费（二期方案 5.6、第 9 章"补发补扣被当成收入"）。**退票重发后累计收入不变**：不计税的补发不进第 7 步的收入，这一期的税额和没有这笔补发时一模一样；以后各期的 `history` 由服务层按各期生效的 R 和计税收入装配，也不含它（3.1 节）。

**税款差额**（总纲补充口径 C，修订版新增）：封账之后才发现这个月的 R 和扣缴端的不一致，现金的差额（退还多扣的为正、补收少扣的为负）记成一笔挂在**编辑中的月份**上的"税款差额"，关联已封账的原月份，原因必填。对计算它和一笔不计税的补差没有区别——只进实发（2.10 第 10 步）。它真正的作用在累计数：原月份的快照和 R 都不改，以后各期装配 `history.tax_paid_cents` 时，原月份按"存下的 R − 挂在它上面的、没作废的税款差额之和"计（3.1 节），累计跟着扣缴端的数走。作废一笔税款差额（它的所属月份还在编辑中时），累计自动变回去；已作废月份里的记录不算。

**追加包"奖金单独计税"**（只在问题 2 答复"单独计税、且发放在启用之后"时做，总纲 1.4 第 2 条）。算法的要点，写代码前要先拿到政策原文：

1. 新增一个参数键（比如 `tax.bonus_table`，按月换算后的税率表，按税款所属期取值）和 `tax::tax_on_annual_bonus(bonus_cents, table) -> Result<i64, DomainError>`：奖金 ÷ 12 的商查表得适用税率和速算扣除数，应纳税额 = 奖金 × 税率 − 速算扣除数，四舍五入到分；不进累计（二期方案 5.4）。月度税率表的现行值、"奖金 ÷ 12"查表前要不要先取整**都未核实**。
2. 单独计税的税额怎么存、怎么不混进 `TaxHistory.tax_paid_cents`（它是"累计预扣"的已扣税额，不含单独计税的奖金税），要看表结构要不要动；等问题 2 答复后在总纲里定，不在第 1 步的契约里。存储那边 `tax_method = separate` 已经预留（总纲 3.1.7）。

### 2.13 实发为负（二期方案 5.3、5.6，问题 13）

扣款超过应发时（内退、待岗、长期无薪假的人常见）：V 算出来是负数，计算不拦、金额照算，这一行照常存。这样的行没处理之前不能封账，处理办法二选一——把负数记成一笔"欠扣"，下个月做一笔不计税的补扣；或者填上手工处理的说明——这是服务层封账检查的事（`service.md`）。

领域层只做两件事：`net_cents` 原样是负数；提醒的文字放在 `payroll_run::NEGATIVE_NET_HINT`，服务层按 `net_cents < 0` 的行拿去生成提醒（`PeriodOutput` 没有提醒的栏目，第五部分 5.2 第 6 条）：

> 实发工资为负（扣款超过了应发）。处理办法二选一：把负数记成一笔「欠扣」，下个月做一笔不计税的补扣；或者在这一行填上手工处理的说明。不处理的行不能封账。

## 三、期初累计数和快照

### 3.1 期初累计数怎样并入累计（二期方案 5.4"年中启用"、问题 9）

期初累计数（`tax_opening`，一人一年一条）是"本纳税年度截至某一期（含）的累计数"。系统里没有本纳税年度以前税款所属期的数据时，每人录一条；启用正好在年度第一个税款所属期时全部为零、不用录。

把一个人的某一次发放（税款所属期 P，下面叫"本期"）要用的 `TaxHistory` 装配出来，是服务层的事（总纲 WP9 的验收、`service.md` 3.4）。领域层只提供相加的函数（`TaxHistory::accumulated`）、从一笔快照取回计税三项的函数（`payroll_run::tax_amounts`）和期初数的校验（`check_opening`）；下面几条是两边共同遵守的规则，和 `service.md` 3.4 的第 1～6 步是同一句话，改一处要同时改另一处：

1. **只认同一年的那一条**：取这个人在 `P.tax_year()` 这一年的一条期初数；别的年度的不用。启用正好在年度第一个税款所属期时没有期初数，`history` 就是全零。
2. **期初数只覆盖到它写的那一期**：只有 `as_of_month < P` 时才用，记 `floor = as_of_month`；`as_of_month` 不早于 P 是填错了（期初数是"截至上一期"的），这个人不进本月的输入，由服务层提示去检查。没有期初数时 `floor` 取本年度第一期之前的那一期。
3. **起点是期初数**：`history` 的五项从期初数的五项出发（累计收入、累计专项扣除、累计专项附加扣除和其他扣除、累计已预扣预缴税额、任职受雇月份数）。期初数是起点，以后每一期都是"期初数 + 之后各期"，**只加这一次**，不会每期再加一遍（总纲第五章对 WP5 的评审重点"期初累计数只加一次"）。
4. **加上中间已经封账的各期**：同一个纳税年度里，之前的月份（已封账、税款所属期在本纳税年度、排在本期之前）里税款所属期 q 满足 `floor < q < P` 的每一期，各加：
   - 收入：那一期各份（这个人计发的）的计税收入之和——用 `payroll_run::tax_amounts` 从各份快照算，就是 `calculate` 第 7 步"本笔的收入"（2.10），服务层不另写公式；
   - 专项扣除：同一批各份的"税前扣除的三险一金"之和（同期发几份就加几份的，2.9）；
   - 其他扣除分两部分。**来自扣除记录的部分按"应扣"算**：按扣除记录**现在**的起止月份算出来的那一期应扣月合计（`start_month <= q <= end_month` 的每条记录的每月金额之和），不取已封账月份当时记的数；一个税款所属期只算一次，人在名单里即可、不计发的月份也算。**手工填的"其他扣除"项**（企业年金之类）仍取那一期各份快照里的数。理由（修订版采纳了存储与服务分册的修订说明和交付分册问题 11）：扣除记录的起始月可以填进已封账的税款所属期（总纲 1.4 问题 28，封账只锁结果、不锁输入的日期段），已封账月份的数不能改，少扣的只能靠累计数在编辑中的月份补回来；取"当时记的数"就永远补不回来。`q <= floor` 的部分不按记录重算——期初数以扣缴端的数为准，含了截至那一期的一切，要补就改期初数；
   - 税额：那一期各份**生效**的 R 之和——按扣缴端的数改过的，算改过的数；挂着税款差额的原月份按"存下的 R − 税款差额之和"计（见下面"税款差额"）；
   - 任职受雇月份数：+1。一个税款所属期只算一个月，不管那一级发了几份；人在名单里即可，不计发的月份也算（总纲补充口径 A，待财务确认）。
5. **同期的前几笔**：P 这一期的前面各笔（已封账）里这个人在名单上，`history.months_employed` 再 +1——减除费用一期只计一次，本期那一个月由服务层数进来，领域层看到 `claims_month = false` 就不再加（2.9）。它们的收入、扣除放进 `sibling`（第三项 = 前几笔快照输入里实际认领的 `tax.extra_deduction_cents` 加它们手工的"其他扣除"），税额放进 `already_withheld_cents`，**不往 `history` 的累计数里加**。`sibling` 记 `Some(三项合计)` 当且仅当同期的前几笔里这个人在名单里：**不计发的那些笔三项都是 0，也记 `Some`**，免得 `calculate` 的防呆（"`claims_month = false` 而 `sibling` 是 `None`"，2.10 第 7 步）误报；`claims_month = sibling.is_none()`。本笔认领的扣除额 `extra_deduction_cents` 按 2.9：认领本期月份时就是本期的应扣月合计；不认领时是"应扣月合计 − 同期前几笔快照输入里认领的数之和"——前几笔封账之后才登记、起始月落在本期的扣除记录由本笔补认领；**只数前几笔里计发的那些笔，不计发的按 0 计**（它没有真的认领，不算"认领过"；总纲 3.3 `extra_deduction_cents` 的注释，第 2 轮修订）。
6. **年度第一个税款所属期**：`history` 全零。12 月工资次年 1 月发放的，税款所属期是新一年的 1 月，不带上一年任何累计。
7. 各步相加都用 `TaxHistory::accumulated`（`checked_add`，溢出报错），不要各处自己写加号。

**不计发的人不走上面几步**：服务层把他的 `tax` 整个装配成零——`history` 全零、`sibling = None`、`already_withheld_cents = 0`、`claims_month = true`、`extra_deduction_cents = 0`，只有 `agent_tax_cents` 照名单行（总纲 3.3 `EmployeeTaxContext` 的注释、`service.md` 3.3 第 9 步，第 2 轮修订）。`calculate` 第 1 步本来就跳过他；写零是为了他那一行快照里不留下"好像认领过扣除"的数——以后同一期的后一笔算上面第 5 条的 X 时，才不会把他那笔当成认领过（他的快照输入里这一项本来就是 0，两处一起保险）。

**封账后才发现的税额差异：税款差额**（总纲补充口径 C、3.1.7，修订版新增）。封账后才发现这个月的 R 和扣缴端的不一致（二期方案 5.6"税本身的差异"），现金的差额——退还多扣的为正、补收少扣的为负——记成一笔"税款差额"（`pay_adjustment.kind = tax_difference`）：挂在本月或之后的编辑中月份上、关联已封账的原月份、不计税、金额带符号、原因必填。计算里它只进实发（2.10 第 10 步）。装配以后各月的累计时：原月份的已预扣税额 = 那个月存下的 R − 挂在它上面的、没作废的税款差额的金额之和；同期的前几笔照样更正 `already_withheld_cents`；已作废月份里的记录不算（`service.md` 3.4、总纲 WP9 和 WP15 的验收）。领域层只要求一条：装配出来的 `history.tax_paid_cents`、`already_withheld_cents` 必须是这样更正过的、**实际扣缴**的数。更正后小于 0 的（登记的退还比原月份实际扣的还多），服务层保存税款差额时就拦——退还的不能超过原月份那个人的"存下的 R − 已登记的税款差额"（总纲 3.6、8.7"服务 3"，请财务确认）；漏进来的由 `tax_for_period` 第 1 步的负数检查挡住（2.9），这个人进"算不出来"。

**`check_opening(opening, params) -> Result<Option<DomainError>, DomainError>`**（保存期初数时由服务层调用）

- `params` 是**按税款所属期 = `as_of_month` 那一期取出的个税参数**（减除费用标准、预扣率表）：服务层用 `pay_rule::effective` 按 `opening.as_of_month.0` 取 `tax.basic_deduction`、`tax.withholding_table` 两版并校验，不走要取齐全部参数的 `resolve`（总纲 3.6 `save_tax_openings`、8.2 第 (d) 条）。期初数是截至那一期的累计，核对它的税额要用那一期的税率表，不是现行的。个税参数还没设置时服务层不调它，跳过依赖参数的那条提醒，不拦录入。
- `Err`（不能保存）：`as_of_month` 的年份和 `tax_year` 不一致；`months_employed` 大于 `as_of_month` 的月份数（1 月最多 1、12 月最多 12）；任何一项累计金额是负数。
- `Ok(Some(提醒))`（可以保存，要提示）：
  - 累计已预扣预缴税额比"按期初的累计收入、扣除、月份数和**那一期**的参数算出来的税额"还大——"期初的累计已预扣税额比按累计收入算出来的还多，请核对"（以前可能单独计税过奖金，或者累计收入没有录全）；
  - 任职受雇月份数是 0 而累计收入不为 0。
- `Ok(None)`：没有问题。

提醒不拦：期初数是扣缴申报系统里的数，系统的参数、口径都可能和它对不上，以录进来的数为准。

### 3.2 快照存什么、怎样编码（二期方案 5.7，总纲 2.6、3.3）

**存的时机**：封账那一刻，一人一行写进 `pay_snapshot`（含不计发的人）；`document_json` 就是 `SnapshotDoc { format: 1, input }`，`input` 是只含这一个人的 `PeriodInput`。编辑中的月份每次计算只把用到的参数版本记在 `pay_period.rule_versions_json` 上（`pay_rule::resolved_versions`），不存完整快照。

**`document_json` 里的内容**——`PeriodInput` 的每个字段，自包含，复算不查库：

| 字段 | 存的是封账那一刻的什么 |
|---|---|
| `month`、`tax_period` | 工资月份、税款所属期 |
| `items` | 当时的工资项目和各自的属性（名称、是否计入应发、计税属性、取整方式……），含停用的项目 |
| `rules` | 这次计算用到的每一个参数的版本：键、生效月份、值（原文） |
| `employee_id`、`employee_no`、`name`、`department_name`、`member_id` | 工号、姓名、部门名称（取名单时算出的月末部门）、名单上的编号 |
| `pay_method`、`included` | 名单口径、本月是否计发 |
| `standard` | 薪酬标准取的是哪一段：编号、生效月份、金额 |
| `employed` | 不足月的在职起止日；整月是 `null` |
| `manual`、`texts` | 每一项手工录入的数（取整**之前**的录入值）、文字项 |
| `adjustments` | 本月落到这个人名下的一次性发放、补差、税款差额：编号、种类、金额、计税方式、名目（不计税时才有）、是否计入应发、是否计入工会经费基数 |
| `overrides` | 被按扣缴端的数改过的 R |
| `tax.history` | 期初累计数加上本期之前各已封账税款所属期的合计（3.1 装配出来的那五个数；其他扣除里来自扣除记录的部分按"应扣"算，税额已经扣掉税款差额） |
| `tax.sibling`、`tax.already_withheld_cents`、`tax.claims_month` | 同一税款所属期里别的工资月份已经计提的数（前几笔里这个人不计发的也记 `Some`，三项是 0）、本笔认不认领月份 |
| `tax.extra_deduction_cents` | 本笔认领的专项附加扣除和其他扣除的月合计（扣除记录本身不进快照，总纲 2.6 修订版） |
| `tax.agent_tax_cents` | 封账前录入的扣缴端税额 |

不计发的人，`tax` 这一组整个是零（服务层装配的，3.1 节），只有 `tax.agent_tax_cents` 照名单行。不存身份证号（导出时按当时的选择从档案取，总纲 2.6）。扣除记录在快照里只有本笔认领的合计，没有逐条的编号和起止月份——复算够用；要知道"当时按哪几条扣除算的"到库里查（总纲 2.6 修订版采纳了本分册第一版的提议：记录清单不进快照，5.2 第 9 条）。

**编码**：JSON 文本，字段名就是 Rust 的字段名。

- 金额都是整数"分"；参数的值是原文（`value_text`），不在快照里转成数——复算时走同一个 `resolve`、同一套校验。
- 日期写成 `YYYY-MM-DD`，年月写成 `YYYY-MM`，都是字符串。`employed` 是 `null` 或 `["2027-03-15","2027-03-31"]`。
- 编号（`EmployeeId` 等）是整数。

**三处不能直接派生的地方**（按现有代码做不到，总纲 2.6 修订版定下了做法——本分册第一版提出，8.3 第 1 条采纳）：

1. **`jiff::civil::Date` 没有 serde 实现**。工作区的 jiff 没有开 `serde` 特性（根 `Cargo.toml:66` 是 `jiff = "=1.1.0"`），一期也是有意不开的——`ChangeRef` 里的日期就是写成文本（`crates/hr-domain/src/model.rs:424`）。做法：给 `Date` 类型的字段加 `#[serde(with = "…")]`，用 `crate::dates::format_day` / `parse_day` 在文本和日期之间换。不开 jiff 的 `serde` 特性：那要改根 `Cargo.toml`（总纲 4.2 里只有 WP0 能改它），也和一期的做法相反；总纲修订版定了不开。
2. **`YearMonth` 没有派生 serde**（`crates/hr-domain/src/dates.rs:11-16`）。做法：`PayMonth`、`TaxPeriod` 在 `pay_model.rs` 里手写 `Serialize` / `Deserialize`（`"2027-03"` 这样的字符串）；直接用到 `YearMonth` 的字段（`PayRule.effective_from`、`StandardRef.effective_from`、`TaxDeduction` 的起止月份）各加 `#[serde(with = "…")]`，指到同一对文本转换函数。这样不用动 `dates.rs`——总纲修订版定了不改它（`dates.rs` 不在总纲 4.2 的归属表里）。
3. **`define_id!` 的编号类型没有派生 serde**（`crates/hr-domain/src/model.rs:12-24`）。做法：WP1 给这个宏加上派生（1.1 节）。

其余枚举直接派生 `Serialize, Deserialize`（`#[serde(rename_all = "snake_case")]`，同一期的 `ItemStatus`）；`Rounding` 在快照里写成它的存库文字（`"yuan:half_up"`），用 serde 的 `into` / `try_from` 做，认不出的文字解码时报错、不兜底（和读库用的 `parse()` 不是一回事）——快照是程序自己写的，写坏了就是坏了。

**格式版本**：`SNAPSHOT_FORMAT = 1`。凡是会让"同一段输入算出不同结果"的改动（公式、取整位置、某个字段含义变了），都要升版本号并同步更新样例，评审时看得见；只往后加字段、加了 `#[serde(default)]` 且不改计算结果的，不升版本。

### 3.3 复算怎样保证和当时一致（二期方案 5.7）

1. **用同一个 `calculate`**。`replay` 把 `document_json` 解码成 `SnapshotDoc`，原样交给 `calculate`，不另写一套公式。
2. **输入自包含**。`document_json` 里有这个人用到的全部输入（3.2 的表），复算不查库——封账以后薪酬标准、扣除记录、规则怎么改都不影响。
3. **没有藏着的输入**。`calculate` 不读时钟、不查库、不读环境变量、不依赖容器的迭代顺序（2.10 末尾"确定性"）。
4. **没有浮点**。同样的 `Decimal` 运算顺序得到同样的结果。
5. **样例钉住**。仓库里带一份编造的快照样例和它的期望结果，单元测试每次都重算一遍（3.4）——以后改了程序，旧快照重算的结果必须不变，否则测试不过。
6. **改了公式就认不出**。格式版本对不上的快照，`decode` 直接报"认不出"（"快照的格式版本是 2，本程序只认 1"），不猜着算。

**`replay(json, stored) -> Result<ReplayDiff, DomainError>`**

1. `doc = decode(json)?`。
2. `output = calculate(&doc.input)?`——整月级的 `Err` 原样返回。
3. `output.problems` 里有这个人 → `Err`："复算时算不出来：{那条问题的文字}"。封账时这一行是算得出来的，算不出来说明程序变了或快照坏了。
4. 逐项比 `output.lines[0]` 和 `stored`：`included`、`overrides`、`texts`、`amounts`、`net_cents`。`amounts` 取两边键的并集逐个比，缺的一边按 0 报；每一处金额的差异记一条 `ReplayDifference { item_code, stored_cents, replayed_cents }`。
5. `matched` = 以上全部相等。`Ok(ReplayDiff { matched, differences })`。

`included`、`overrides`、`texts` 不一致而金额都相等时，`matched` 是 `false` 但 `differences` 是空的——服务层只认 `matched`，不要拿"`differences` 非空"当不一致的判据（第五部分 5.2 第 10 条）。

### 3.4 快照样例（WP8，`crates/hr-domain/src/snapshot/` 下，`include_str!` 引进来）

文件 `sample-01.json`，内容全部编造，建议排版成多行的 JSON 便于评审；测试断言的是解码之后的值和重算的结果，不是文件的字节。

| 内容 | 值 |
|---|---|
| `format` | 1 |
| `month` / `tax_period` | 2027-03 / 2027-04 |
| `items` | 总纲 3.4 的 25 个预置项目，默认属性 |
| `rules` | 总纲 3.5 里"计算要用"的 12 个键的参考值各一条（`pay.holidays` 不带），生效月份都是 2027-01，都没有作废 |
| 工号、姓名、部门 | T0002、某乙、综合部；`member_id` 12 |
| `pay_method` / `included` | annual / true |
| `standard` | 编号 7、生效月份 2027-01、年度薪酬 360,000.00 |
| `employed` | null（整月） |
| `manual` | 考勤扣款 300.00、驻村补贴 500.00、代扣养老 800.00、代扣其他单位养老 100.00、代扣失业 20.00、代扣医疗基本险 100.00、大病医疗 1.00、代缴公积金 1,234.56；其余手工项没有 |
| `texts` | 备注："三月起执行新标准" |
| `adjustments` | 一笔：编号 31、补发（`back_pay`）、+10,000.00、并入当月、不计入应发、不计入工会经费基数、名目空 |
| `overrides` | 空 |
| `tax.history` | 收入 35,200.00、专项扣除 4,312.00、其他扣除 4,000.00、已预扣 506.64、任职受雇月份 2（前面两期各发过一次 17,600.00 的工资） |
| `tax.sibling` / `already_withheld_cents` / `claims_month` | null / 0 / true |
| `tax.extra_deduction_cents` | 2,000.00（本期应扣月合计：子女教育一个子女，前几笔没有） |
| `tax.agent_tax_cents` | null |

**期望结果**（`PayLineResult.amounts`，单位分；`net_cents = Some(2_471_668)`，`overrides` 空）：

| 项目 | 分 | 元 |
|---|---|---|
| `annual_salary` | 36_000_000 | 360,000.00 |
| `fixed_wage` | 1_200_000 | 12,000.00 |
| `advance_performance` | 540_000 | 5,400.00 |
| `attendance_deduction` | 30_000 | 300.00 |
| `village_allowance` | 50_000 | 500.00 |
| `social_pension` | 80_000 | 800.00 |
| `social_pension_other` | 10_000 | 100.00 |
| `social_unemployment` | 2_000 | 20.00 |
| `social_medical` | 10_000 | 100.00 |
| `social_critical_illness` | 100 | 1.00 |
| `social_hpf` | 123_500 | 1,235.00（录入 1,234.56，到元、四舍五入） |
| `gross_pay` | 1_760_000 | 17,600.00 |
| `social_total` | 225_600 | 2,256.00 |
| `income_tax` | 55_332 | 553.32（累计应纳税所得额 35,332.00 × 3% − 506.64） |
| `deduction_total` | 280_932 | 2,809.32 |
| `after_tax` | 1_479_068 | 14,790.68 |
| `union_fee` | 7_400 | 74.00（14,790.00 × 0.5% = 73.95） |
| `net_pay` | 2_471_668 | 24,716.68（14,790.68 − 74.00 + 10,000.00） |

`amounts` 里没有 `fixed_amount`（年薪制的人没有固定发放额）。以后每升一次 `SNAPSHOT_FORMAT`，更新这个样例并保留当时的期望值，评审时看得到改了什么。

## 四、单元测试清单

**写法**：测试放在各模块文件底部的 `#[cfg(test)] mod tests { use super::*; … }`，和一期一样（`crates/hr-domain/src/money.rs:69-134`）；测试函数用英文蛇形命名，断言的文字里写中文说明。各工作包的验收命令照总纲 4.3，按模块名过滤：`cargo test -p hr-domain money`、`pay_model`、`pay_rule`、`tax`、`payroll`、`snapshot`；每个包做完之后整条 `cargo test -p hr-domain` 都要过。断言里的金额一律写整数分（`1_760_000`）。

**派生**：`PeriodInput`、`PeriodOutput` 和它们的组成部分（`EmployeePayInput`、`StandardRef`、`AdjustmentInput`、`EmployeeTaxContext`、`PayLineResult`、`PayProblem`、`TaxHistory`、`TaxPeriodAmounts`、`TaxResult`、`DayCount`、`UnionRule`、`ProrationRule`、`WithholdingBracket`、`WithholdingTable`、`TaxParams`、`PayRuleSet`、`ReplayDifference`、`ReplayDiff`）都派生 `Debug, Clone, PartialEq, Eq`——测试要比较它们；输入一侧另带 `Serialize, Deserialize`（3.2 节）。

**共用的夹具**（全部编造；放在各模块自己的 `tests` 里，或者由 WP1 抽一个只在测试里编译的公共模块）：

```rust
fn day(y: i16, m: i8, d: i8) -> Date { Date::new(y, m, d).expect("测试日期有效") }   // 同一期各处的写法
fn ym(y: i16, m: i8) -> YearMonth { YearMonth::new(y, m).expect("测试月份有效") }
fn pay(y: i16, m: i8) -> PayMonth { PayMonth(ym(y, m)) }
fn tax(y: i16, m: i8) -> TaxPeriod { TaxPeriod(ym(y, m)) }
fn dec(text: &str) -> Decimal { Decimal::from_str_exact(text).expect("测试比例有效") }

/// 参考值的预扣率表七级（单位分）。
fn table() -> WithholdingTable { /* 3_600_000/0.03/0, 14_400_000/0.10/252_000, 30_000_000/0.20/1_692_000,
                                    42_000_000/0.25/3_192_000, 66_000_000/0.30/5_292_000,
                                    96_000_000/0.35/8_592_000, None/0.45/18_192_000 */ }
fn params() -> TaxParams { TaxParams { basic_deduction_cents: 500_000, table: table() } }
fn rule(id: i64, key: &str, from: YearMonth, value: &str) -> PayRule { /* 没有作废的一条版本 */ }
/// 计算要用的 12 个键的参考值各一条，生效月份 2027-01，编号 1 到 12（pay.holidays 不带；第 12 条是 pay.close_change_ratio = "0.10"）。
fn reference_rules() -> Vec<PayRule>;
fn union() -> UnionRule { /* 0.005、税后工资 T、基数到十元四舍五入、经费到元四舍五入 */ }
fn paid() -> ProrationRule { ProrationRule { basis: ProrationBasis::PaidDays, month_paid_days: dec("21.75") } }
fn calendar() -> ProrationRule { ProrationRule { basis: ProrationBasis::CalendarDays, month_paid_days: Decimal::ZERO } }
fn hist(income: i64, special: i64, extra: i64, tax: i64, months: u32) -> TaxHistory;
fn zero() -> TaxHistory { hist(0, 0, 0, 0, 0) }

/// 乙一个普通月份进个税的三项：应发 17,600.00、专项扣除 2,156.00、专项附加扣除 2,000.00。
const NORMAL: TaxPeriodAmounts = TaxPeriodAmounts { income_cents: 1_760_000, special_deduction_cents: 215_600, extra_deduction_cents: 200_000 };
```

### 4.1 money（WP3）

| 测试函数 | 输入 | 期望 |
|---|---|---|
| `decimal_cents_round_half_away_from_zero` | `decimal_to_cents(dec("1.005"))`、`("-1.005")`、`("0.004")`、`("-0.004")`、`("2.5")`、`("123456789012.345")` | `Ok(101)`、`Ok(-101)`、`Ok(0)`、`Ok(0)`、`Ok(250)`、`Ok(12_345_678_901_235)` |
| `decimal_cents_refuse_values_beyond_i64` | `Decimal::MAX` | `Err(MoneyError::OutOfRange(_))` |
| `round_to_multiple_half_up_to_ten_yuan` | `(885_432, 1000, HalfUp)`、`(885_500, …)`、`(885_499, …)`、`(12_450, …)`、`(12_500, …)` | `885_000`、`886_000`、`885_000`、`12_000`（124.50 元离 120 近）、`13_000`（125.00 元恰好一半，进位） |
| `round_to_multiple_half_up_to_yuan` | `(123_456, 100, HalfUp)`、`(123_449, …)`、`(123_450, …)` | `123_500`、`123_400`、`123_500`（1234.50 元恰好一半，进位） |
| `round_to_multiple_floor_goes_to_negative_infinity` | `(885_499, 1000, Floor)`、`(886_001, 1000, Floor)`、`(-885_001, 1000, Floor)`、`(123_401, 100, Floor)` | `885_000`、`886_000`、`-886_000`、`123_400` |
| `round_to_multiple_ceil_goes_to_positive_infinity` | `(885_001, 1000, Ceil)`、`(885_000, 1000, Ceil)`、`(-885_999, 1000, Ceil)`、`(123_401, 100, Ceil)` | `886_000`、`885_000`、`-885_000`、`123_500` |
| `round_to_multiple_half_up_on_negative_numbers` | `(-885_500, 1000, HalfUp)`、`(-885_432, …)`、`(-65_500, …)` | `-886_000`（远离零）、`-885_000`、`-66_000`（−655.00 元恰好一半，远离零） |
| `round_to_multiple_with_unit_one_or_zero_amount` | `(123_456, 1, HalfUp)`、`(0, 1000, HalfUp)` | `123_456`、`0` |

### 4.2 pay_model（WP1）

| 测试函数 | 输入 | 期望 |
|---|---|---|
| `enums_round_trip_through_their_stored_text` | 每个枚举的每个值：`parse(as_str(v))` | 等于 `v`。存库文字：`PayItemKind` = `input` / `earning` / `deduction` / `subtotal` / `text`；`PaySource` = `employee` / `standard` / `manual` / `formula`；`PayFormula` = `fixed_from_annual` / `advance_from_annual` / `standard_amount` / `gross` / `social_total` / `income_tax` / `deduction_total` / `after_tax` / `union_fee` / `net_pay`；`TaxAttribute` = `none` / `taxable` / `pre_tax_insurance` / `other_deduction`；`Rounding` = `cent` / `yuan:half_up` / `yuan:floor` / `yuan:ceil` / `ten_yuan:half_up` / `ten_yuan:floor` / `ten_yuan:ceil`；`PayMethod` = `annual` / `monthly`；`StandardSource` = `manual` / `early_retirement`；`PeriodStatus` = `open` / `closed` / `voided`；`JoinSource` = `rule` / `manual`；`EntryOrigin` = `manual` / `calculated` / `override`；`AdjustmentKind` = `one_off` / `back_pay` / `back_deduct` / `tax_difference`；`TaxMethod` = `merged` / `separate` / `none`；`NoTaxCategory` = `reissue` / `refund_tax` / `collect_tax` / `arrears` |
| `unknown_stored_text_falls_back_as_specified` | 每个枚举 `parse("bogus")` | 表 1.1 的兜底值 |
| `pay_month_parses_only_year_dash_month` | `parse("2027-03")`、`("2027-3")`、`("2027年3月")`、`("202703")`、`("2027-03-01")`、`("")` | `Some`、`None`、`None`、`None`、`None`、`None` |
| `pay_month_knows_its_days_and_neighbours` | `new(2027, 13)`、`new(2027, 0)`；`(2027-03)` 的 `first_day`、`last_day`、`display`；`(2027-02).last_day()`；`(2028-02).last_day()`；`(2027-01).previous()`；`(2026-12).next()`；年份 `i16::MAX` 的 12 月 `.next()` | `None`、`None`；`2027-03-01`、`2027-03-31`、`"2027-03"`；`2027-02-28`；`2028-02-29`（闰年）；`2026-12`；`2027-01`；`None` |
| `pay_month_orders_across_years` | `pay(2026,12) < pay(2027,1)`；`of(day(2027,3,15))` | `true`；`pay(2027,3)` |
| `tax_period_knows_its_year_and_first_period` | `tax(2027,3).tax_year()`；`tax(2027,1)`、`tax(2027,12)`、`tax(2026,12)` 的 `is_first_of_year()` | `2027`；`true`、`false`、`false` |
| `default_policy_follows_the_status_codes` | `"on_duty"`、`"standby"`、`"early_retired"`、`"not_joined"`、`"left"`、`"retired"`、`"something_new"` | `Annual`、`Monthly`、`Monthly`、`Excluded`、`Excluded`、`Excluded`、`Excluded` |
| `old_attribute_json_without_pay_reads_as_none` | `{"counts_as_active":true,"roster":"active"}`；`{"pay":"monthly"}` | `pay == None`；`pay == Some(PayPolicy::Monthly)` |
| `snapshot_types_round_trip` | `serde_json::to_string(&pay(2027,3))`、`(&tax(2027,3))`、`(&EmployeeId(5))`、`(&Rounding::Yuan(RoundMethod::HalfUp))`，再各自读回来 | `"2027-03"`、`"2027-03"`、`5`、`"yuan:half_up"`（3.2 节的编码）；读回来相等 |
| `rounding_knows_its_unit_and_method` | `Cent`、`Yuan(Floor)`、`TenYuan(Ceil)` 的 `unit_cents()` 和 `method()` | `(1, HalfUp)`、`(100, Floor)`、`(1000, Ceil)` |

`PayMonth` 和 `TaxPeriod` 是两个类型这一条由编译器保证，没有运行时测试。

### 4.3 pay_rule（WP3）

| 测试函数 | 输入 | 期望 |
|---|---|---|
| `every_rule_is_registered_once` | `RULES` | 16 个键不重复、都带小数点，名称和说明不为空；13 个按工资月份、3 个按税款所属期；`pay.close_change_ratio` 的参考值是 `"0.10"` |
| `reference_values_pass_their_own_validation` | 每个参考值不为空的键：`validate_rule(key, default_value(key))` | `Ok(())` |
| `ratios_are_non_negative_with_at_most_four_decimals` | `parse_ratio`：`"0.40"`、`" 0.005 "`、`"1"`、`"0.40000"`；`"-0.1"`、`"0.12345"`、`"1.0001"`、`"abc"`、`""` | `Ok(0.40)`、`Ok(0.005)`、`Ok(1)`、`Ok(0.4)`；后五个 `Err`，文字依次含"0 到 1"、"最多 4 位小数"、"0 到 1"、"不是数"、"不是数" |
| `rule_values_are_checked_by_kind` | 见下表 | 见下表 |
| `effective_takes_the_latest_version_not_after_the_month` | 同一个键三条版本：甲 2026-01、乙 2026-06（已作废）、丙 2027-01；月份 2025-12、2026-03、2026-06、2026-12、2027-01、2027-12 | `None`、甲、甲（作废的跳过）、甲、丙、丙 |
| `effective_breaks_ties_by_larger_id` | 两条未作废、生效月份相同、编号 1 和 2 | 编号 2 的那条 |
| `resolve_reads_each_rule_by_its_own_month` | 见下 | 见下（二期方案 5.8 的单元测试） |
| `resolve_reports_the_first_missing_rule` | `resolve(&[], …)`；去掉 `tax.withholding_table` 的 `reference_rules()` | `Err`，`field == Some("pay.fixed_ratio")`，文字含"还没有设置「固定工资比例」"和"工资规则"；`field == Some("tax.withholding_table")` |
| `resolve_rejects_a_stored_value_that_is_wrong` | `pay.fixed_ratio` 的值是 `"0.12345"` | `Err`，文字含"固定工资比例"和"最多 4 位小数" |
| `resolve_takes_holidays_from_the_latest_version_and_sorts_them` | `pay.holidays` 两版：2026-01 起 `["2027-05-01","2027-01-01"]`，2027-06 起 `["2027-10-01"]`；工资月份 2027-05、2027-07 | `[2027-01-01, 2027-05-01]`；`[2027-10-01]` |
| `resolve_allows_no_holidays` | `reference_rules()`（没有 `pay.holidays`） | `Ok`，`holidays` 为空 |
| `resolve_allows_a_missing_close_change_ratio` | `reference_rules()` 去掉 `pay.close_change_ratio` 那一条 | `Ok`，不报错，`close_change_ratio == dec("0.10")`（取参考值；总纲 WP3 的验收、8.7 意见 3）；其余字段和没去掉时一样；`resolved_versions` 也 `Ok`，是 11 项、不含这个键 |
| `resolve_skips_month_paid_days_under_calendar_days` | 折算方式 `calendar_days`、没有 `pay.month_paid_days`；折算方式 `paid_days`、没有它 | 前者 `Ok`，`proration.month_paid_days == 0`；后者 `Err`，`field == Some("pay.month_paid_days")` |
| `payday_needs_both_settings` | 两条都没有；只有 `pay.pay_day = "15"`；`"15"` 和 `"1"`；`"0"` 和 `"1"`；`"15"` 和 `"2"` | `Ok(None)`；`Err`，文字含"要一起设置"；`Ok(Some(PaydayRule { day: 15, lag_months: 1 }))`；`Err`；`Err` |
| `default_pay_date_handles_month_ends_and_year_ends` | 见下 | 见下 |
| `withholding_table_round_trips_through_its_text` | `parse_withholding_table(参考 JSON)`；`format_withholding_table(&table())` 再解析；文字本身 | `table()`；相等；文字含 `"up_to":"36000.00"`、`"rate":"0.03"`、`"quick_deduction":"0.00"`，最后一级是 `"up_to":null`，没有千分位逗号 |
| `deduction_standards_round_trip_through_their_text` | `parse_deduction_standards(参考 JSON)`；`format_deduction_standards(&行)` 再解析 | 第一行 `kind == "child_education"`、`monthly_cents == Some(200_000)`，大病医疗那一行 `monthly_cents == None`；往返相等 |
| `holidays_are_parsed_sorted_deduplicated_and_formatted` | `parse_holidays("[\"2027-02-06\",\"2027-01-01\",\"2027-01-01\"]")`；`format_holidays(&[2027-02-06, 2027-01-01])` | `[2027-01-01, 2027-02-06]`；`["2027-01-01","2027-02-06"]` |
| `resolved_versions_lists_the_versions_resolve_uses` | `reference_rules()`；`pay.fixed_ratio` 两版（2026-01 起 `0.40`、2027-01 起 `0.45`）加工资月份 2026-12、2027-01；去掉一个键 | 12 项，都是 `(ym(2027, 1), 参考值)`，`pay.holidays` 不在其中；`"0.40"`、`"0.45"`；`Err` 和 `resolve` 报的相同 |

`rule_values_are_checked_by_kind` 的每一行（合法的 `Ok(())`，非法的 `Err` 且文字含最后一列）：

| 键 | 合法 | 非法 → 文字含 |
|---|---|---|
| `pay.fixed_ratio` | `"0.40"` | `"0.12345"` → "最多 4 位小数"；`"-1"` → "0 到 1"；`"1.5"` → "0 到 1" |
| `pay.union_ratio` | `"0.005"` | `"-0.005"` → "0 到 1" |
| `pay.union_base` | `"after_tax"`、`"gross"` | `"net"` → "只能是" |
| `pay.union_round_base` | `"ten_yuan:half_up"` | `"yuan:bankers"` → "取整方式" |
| `pay.union_round_fee` | `"yuan:floor"`、`"yuan:ceil"` | `"到元"` → "取整方式" |
| `pay.proration_basis` | `"paid_days"`、`"calendar_days"` | `"by_day"` → "只能是" |
| `pay.month_paid_days` | `"21.75"`、`"31"` | `"0"`、`"31.5"`、`"21.87654"` → "大于 0、不超过 31"或"最多 4 位小数" |
| `pay.pay_day` | `"15"`、`"31"` | `"0"`、`"32"`、`"abc"`、`"15.5"` → "1 到 31" |
| `pay.pay_month_lag` | `"0"`、`"1"` | `"2"` → "0 或 1" |
| `tax.basic_deduction` | `"5000.00"`、`"5,000"` | `"五千"`、`"-1"`、`""` → "要写成金额" |
| `tax.withholding_table` | 参考 JSON | `"[]"` → "至少一级"；最后一级带 `"up_to"` → "最后一级"；上限不是从小到大 → "不大于前一级"；`"rate":"1.2"` → "0 到 1"；速算扣除数 `"-1"` → "不能是负数"；`"up_to":36000`（JSON 数字）、多一个不认识的键、`"坏 json"` → "格式" |
| `tax.deduction_standards` | 参考 JSON | `"坏 json"`、`"monthly":2000`（JSON 数字）→ "格式"；`kind` 为空 → "扣除项目"；`kind` 重复 → "出现了两次"；`"monthly":"-1"` → "不能是负数" |
| `pay.close_change_ratio` | `"0.10"`、`"1"` | `"1.5"`、`"-0.1"` → "0 到 1"；`"0.12345"` → "最多 4 位小数" |
| `pay.holidays` | `"[]"`、`"[\"2027-01-01\",\"2027-02-06\"]"` | `"[\"2027-02-30\"]`、`"[\"春节\"]`、`"[\"2027-2-6\"]` → "日期"；`"[20270101]`、`""`、`"坏 json"` → "格式" |
| `no.such.key` | — | `"1"` → "没有名为" |

`resolve_reads_each_rule_by_its_own_month` 的输入：`pay.fixed_ratio` 两版（2026-01 起 `0.40`，2027-01 起 `0.45`）；`tax.basic_deduction` 两版（2026-01 起 `5000.00`，2027-01 起 `6000.00`）；`tax.withholding_table` 两版（2026-01 起是参考值，2027-01 起的第一级预扣率改成 `0.05`、其余不变）；其余 9 个计算要用的键的参考值从 2026-01 起。

| 工资月份 | 税款所属期 | 期望 |
|---|---|---|
| 2026-12 | 2027-01（1 月发放的 12 月工资表） | `fixed_ratio == 0.40`（旧比例，按工资月份取）；`tax.basic_deduction_cents == 600_000`、第一级预扣率 `0.05`（按税款所属期取，已是新年） |
| 2027-01 | 2027-02（2 月发放的 1 月工资表） | `fixed_ratio == 0.45`；`600_000`、`0.05` |
| 2026-12 | 2026-12（当月发放） | `fixed_ratio == 0.40`；`500_000`、`0.03` |

`default_pay_date` 的各行：

| 规则 | 工资月份 | 期望 |
|---|---|---|
| 31 日、当月发 | 2027-01 | `Some(2027-01-31)` |
| 31 日、当月发 | 2027-02 | `Some(2027-02-28)` |
| 31 日、当月发 | 2028-02 | `Some(2028-02-29)` |
| 30 日、当月发 | 2027-02 | `Some(2027-02-28)` |
| 15 日、次月发 | 2026-12 | `Some(2027-01-15)`（跨年：12 月工资次年 1 月发） |
| 31 日、次月发 | 2027-01 | `Some(2027-02-28)` |
| 10 日、当月发 | 2027-06 | `Some(2027-06-10)` |
| 没有设置 | 任意 | `None` |

### 4.4 tax（WP5）

| 测试函数 | 输入（`history`、`current`、`already_withheld`、`claims_month`，单位分） | 期望 |
|---|---|---|
| `no_income_means_no_tax` | `zero()`、`(0, 0, 0)`、0、true | `taxable_cents == -500_000`；`period_tax_cents == 0`；`this_tax_cents == 0`；`cumulative.months_employed == 1` |
| `first_period_of_a_year_starts_from_zero` | `zero()`、`NORMAL`、0、true | `taxable_cents == 844_400`；`period_tax_cents == 25_332`；`this_tax_cents == 25_332`；`cumulative == hist(1_760_000, 215_600, 200_000, 25_332, 1)` |
| `second_and_third_periods_subtract_earlier_tax` | 第 2 期：`hist(1_760_000, 215_600, 200_000, 25_332, 1)`、`NORMAL`、0、true；第 3 期：`hist(3_520_000, 431_200, 400_000, 50_664, 2)`、`NORMAL`、0、true | 第 2 期 `taxable_cents == 1_688_800`、`period_tax_cents == 25_332`（按累计法 50_664，减已扣的 25_332）；第 3 期 `taxable_cents == 2_533_200`、`period_tax_cents == 25_332`（75_996 − 50_664） |
| `tax_bracket_boundaries_are_inclusive` | `tax_on_cumulative`：3_600_000、3_600_001、14_400_000、14_400_001、30_000_000、30_000_001、42_000_000、42_000_001、66_000_000、66_000_001、96_000_000、96_000_001 | 108_000、108_000、1_188_000、1_188_000、4_308_000、4_308_000、7_308_000、7_308_000、14_508_000、14_508_000、25_008_000、25_008_000（每级边界多 1 分，税额不变——换到下一级、减速算扣除数） |
| `one_more_yuan_at_the_boundary_follows_the_next_bracket` | `hist(5_280_000, 646_800, 600_000, 75_996, 3)`（乙前三期之后的累计）；`current` 收入 1_982_400、1_982_401、1_982_500，专项扣除 215_600、其他扣除 200_000；0；true | 累计应纳税所得额 3_600_000、3_600_001、3_600_100；本期税额依次是 32_004、32_004、32_014（按累计法算是 108_000、108_000、108_010，减掉已扣的 75_996） |
| `tax_is_rounded_to_cents_half_away_from_zero` | `tax_on_cumulative`：10_050（100.50 元 × 3% = 3.015）、10_049、1_234_567、0、-1 | 302、301、37_037、0、0 |
| `negative_taxable_base_is_not_taxed` | `zero()`、`(300_000, 122_100, 0)`、0、true | `taxable_cents == -322_100`；`period_tax_cents == 0`；`this_tax_cents == 0`（累计为负，不扣也不退） |
| `top_bracket_is_applied` | `hist(110_000_000, 0, 0, 25_008_000, 11)`、`(0, 0, 0)`、0、true | 月份数 12，累计应纳税所得额 104_000_000（45% − 181,920.00）；`period_tax_cents == 360_000` |
| `twelfth_month_counts_twelve_deductions` | `hist(19_360_000, 2_371_600, 2_200_000, 676_840, 11)`（乙 11 期之后的累计）、`NORMAL`、0、true | `cumulative.months_employed == 12`；`taxable_cents == 10_132_800`；`period_tax_cents == 84_440` |
| `second_payment_in_the_same_period_is_merged` | 第一笔：`zero()`、`NORMAL`、0、true。第二笔：`hist(0, 0, 0, 0, 1)`、`(3_520_000, 431_200, 200_000)`、25_332、false | 第一笔 25_332；第二笔 `taxable_cents == 2_388_800`、`period_tax_cents == 71_664`、`this_tax_cents == 46_332`；两笔相加等于 71_664；第二笔的 `cumulative == hist(3_520_000, 431_200, 200_000, 71_664, 1)` |
| `merging_counts_every_payment_social_deduction` | 同上第二笔，但 `current` 的专项扣除只传一份 215_600 | `this_tax_cents == 52_800`（和 46_332 不相等：少算一份 2,156.00 的社保，多扣 64.68 元，也就是 6_468 分） |
| `merging_claims_the_deduction_once` | 同上第二笔，但 `history.months_employed` 是 2（多算一个月）；是 0（漏了本期那一个月） | `this_tax_cents` 是 31_332；61_332（都不是 46_332） |
| `the_next_period_carries_both_social_deductions` | `hist(3_520_000, 431_200, 200_000, 71_664, 1)`（上面两笔之后的累计）、`NORMAL`、0、true | `taxable_cents == 3_233_200`（累计专项扣除 646_800，是两份的）；`period_tax_cents == 25_332`；`cumulative == hist(5_280_000, 646_800, 400_000, 96_996, 2)` |
| `this_tax_never_goes_negative` | `zero()`、`NORMAL`、30_000、true | `period_tax_cents == 25_332`；`this_tax_cents == 0`；`cumulative.tax_paid_cents == 30_000`（按实际扣的记） |
| `a_later_payment_does_not_add_a_month` | `hist(1_760_000, 215_600, 200_000, 25_332, 2)`、`(3_520_000, 431_200, 200_000)`、25_332、false；对照：`hist(1_760_000, 215_600, 200_000, 25_332, 1)`、`NORMAL`、0、true | 前者月份数仍是 2，`this_tax_cents == 46_332`；对照月份数 2，`this_tax_cents == 25_332` |
| `opening_balances_join_the_cumulative_once` | `hist(10_000_000, 1_200_000, 1_000_000, 120_000, 5)`（期初：收入 100,000.00、专项扣除 12,000.00、其他扣除 10,000.00、已预扣 1,200.00、5 个月）、`NORMAL`、0、true | 月份数 6；`taxable_cents == 6_144_400`；`period_tax_cents == 242_440`（10% − 2,520.00 = 3,624.40，减已预扣 1,200.00） |
| `mid_month_joiner_claims_one_month` | `zero()`、`(520_000, 0, 0)`（入职 13 天，固定工资 3,586.21 + 预发绩效 1,613.79）、0、true | 月份数 1；`taxable_cents == 20_000`；`this_tax_cents == 6_000` |
| `invalid_inputs_are_rejected` | `already_withheld = -1`；`history.tax_paid_cents = -1`；月份数 12 再认领；`table` 为空 | 都是 `Err`：文字分别含"不能是负数"、"不能是负数"、"超过 12"、"预扣率表是空的" |
| `shared_tax_periods_groups_months_paid_in_one_period` | `[(pay(2027,1), tax(2027,2)), (pay(2027,2), tax(2027,2)), (pay(2026,12), tax(2027,1))]`；`[(pay(2027,1), tax(2027,2)), (pay(2026,12), tax(2027,1))]`；同一个月份写两次 | 一组 `TaxPeriodGroup { tax_period: tax(2027,2), months: [pay(2027,1), pay(2027,2)] }`；空；空（重复的月份只算一次，还是不到两个） |
| `tax_history_sums_with_overflow_checks` | `accumulated(&[hist(1, 2, 3, 4, 5), hist(10, 20, 30, 40, 7)])`；`i64::MAX` 加 1 | `hist(11, 22, 33, 44, 12)`；`Err` |
| `opening_balances_are_checked` | `check_opening`，参数都传 `params()`（相当于按 `as_of_month` 那一期取到的是参考值，3.1 节），逐条：`as_of_month` 2027-05、`tax_year` 2026；`as_of_month` 2027-01、月份数 2；累计收入 −1；`as_of_month` 2027-05、月份数 5、累计收入 5_280_000、专项扣除 646_800、其他扣除 600_000、已预扣税额 60_000（按累计算只有 45_996）；月份数 0 而累计收入 1_760_000；`as_of_month` 2027-05、月份数 5、累计收入 5_280_000、专项扣除 646_800、其他扣除 600_000、已预扣税额 45_996 | 前三条 `Err`；第四条 `Ok(Some(提醒))`，文字含"还多"；第五条 `Ok(Some(提醒))`，文字含"月份数是 0"；最后一条 `Ok(None)` |

### 4.5 payroll（WP6）

`check_segments`：

| 测试函数 | 输入 | 期望 |
|---|---|---|
| `overlapping_segments_are_rejected` | 两段：2027-01 起到 2027-06 止、2027-03 起没有截止 | `Err`，`field == Some("standard")`，文字含"时间上重叠"、"2027-01"、"2027-03" |
| `touching_segments_do_not_overlap` | 2027-01～2027-06、2027-07 起没有截止 | `Ok(())` |
| `voided_segments_are_ignored` | 上面重叠的两段，后一段已作废 | `Ok(())` |
| `negative_amount_and_reversed_months_are_rejected` | 金额 −1；截止月份 2027-01、生效月份 2027-03 | `Err` 文字含"不能是负数"；`Err` 文字含"早于生效月份" |
| `segments_of_different_people_do_not_collide` | 两个人的段，月份完全相同 | `Ok(())` |

`standard_for`（除非另说，段是：甲 2026-01～2026-12 年薪制 180,000.00；乙 2027-01 起没有截止、年薪制 200,000.00）：

| 测试函数 | 输入 | 期望 |
|---|---|---|
| `standard_for_follows_the_month_inclusive` | `Annual`，月份 2026-01、2026-12、2027-01、2025-12 | 甲、甲、乙、`Ok(None)` |
| `standard_for_ends_at_the_cutoff_month` | 只有 2027-03～2027-05 的一段；月份 2027-03、2027-05、2027-06 | 这一段、这一段、`None` |
| `standard_for_reports_overlap` | 重叠的两段 | `Err` 文字含"重叠" |
| `standard_for_rejects_a_method_mismatch` | 只有年薪制的段，传 `Monthly` | `Err`，`field == Some("pay_method")`，文字含"重新取名单" |
| `standard_for_ignores_voided_segments` | 甲已作废，月份 2026-06 | `Ok(None)` |

`paid_days`、`proration`（2027-03-01 是周一；清单指 `[2027-03-17 周三, 2027-03-20 周六, 2027-04-04 周日]`）：

| 测试函数 | 输入 | 期望 |
|---|---|---|
| `paid_days_counts_weekdays_inclusively` | 03-01 到 03-31；03-15 到 03-31；03-19 到 03-19；03-20 到 03-21（周六、周日）；03-20 到 03-15 | 23；13；1；0；0 |
| `paid_days_adds_a_holiday_only_when_it_falls_on_a_weekend` | 清单如上：03-01 到 03-31；03-15 到 03-31；03-20 到 03-21 | 24（03-17 本来就是工作日，不多算；03-20 多算一天）；14；1 |
| `proration_returns_none_for_a_whole_month` | (03-01, 03-31)，`paid()` | `Ok(None)` |
| `proration_by_paid_days` | (03-15, 03-31)，`paid()` | `Ok(Some(DayCount { factor_days: 13, basis_days: dec("21.75") }))` |
| `proration_by_paid_days_with_holidays` | 同上，清单如上 | `factor_days == 14` |
| `proration_by_calendar_days` | (03-15, 03-31)，`calendar()`；(2028-02-10, 2028-02-29) | `DayCount { 17, 31 }`；`DayCount { 20, 29 }` |
| `proration_for_someone_leaving_mid_month` | (03-01, 03-19)（离职日 03-20 的前一天），`paid()` | `factor_days == 15` |
| `proration_rejects_reversed_and_cross_month_dates` | (03-20, 03-15)；(02-27, 03-05) | `Err`，`field == Some("employed")`，文字含"晚于"；`Err` 文字含"不在同一个月" |
| `proration_rejects_a_missing_month_paid_days` | `paid()` 但月计薪天数是 0 | `Err`，`field == Some("pay.month_paid_days")` |

`apply_ratio`、`monthly_amount`、`union_fee`、`round_item`：

| 测试函数 | 输入 | 期望 |
|---|---|---|
| `fixed_wage_is_annual_salary_times_ratio_over_twelve` | `apply_ratio(18_000_000, 0.40, None)` | `Ok(600_000)`（180,000.00 × 40% ÷ 12） |
| `advance_performance_multiplies_both_ratios_first` | `apply_ratio(18_000_000, 0.18, None)` | `Ok(270_000)` |
| `prorated_ratio_rounds_only_at_the_end` | 年薪 180,000.00；分子/分母 13/21.75、14/21.75、15/21.75、17/31；比例 0.40 和 0.18 | 固定工资 358_621、386_207、413_793、329_032；预发绩效 161_379、173_793、186_207、148_065 |
| `ratio_rounding_carries_at_exactly_half_a_cent` | (12_000_015, 0.40, None)（4,000.005）；(12_000_010, …)（4,000.0033）；(12_000_020, …)（4,000.0067）；(100, 0.18, None)（0.015）；(100, 0.40, None)（0.0333） | 400_001（五也进位）；400_000；400_001；2；3 |
| `ratio_is_not_rounded_between_steps` | (12_345_678, 0.40, None)（4,115.226）；(12_345_678, 0.18, None)（1,851.8517） | 411_523；185_185 |
| `ratio_rejects_negative_amounts` | (−1, 0.40, None)；(1_000, dec("-0.1"), None) | `Err`；`Err` |
| `monthly_amount_is_prorated_by_the_same_factor` | (300_000, None)；13/21.75；17/31；15/21.75 | 300_000；179_310；164_516；206_897 |
| `monthly_amount_rounds_only_at_the_end` | 23/21.75（3,172.4138）；1/21.75（137.931） | 317_241；13_793 |
| `monthly_amount_rejects_negative_amounts` | (−1, None) | `Err` |
| `union_fee_rounds_the_base_then_the_fee` | `union()`；基数 885_432、885_500、885_499、890_000、9_999（99.99 元） | 44_000（8,854.32 → 8,850.00 → 44.25 → 44.00）；44_000（8,855.00 → 8,860.00 → 44.30 → 44.00）；44_000；45_000（8,900.00 → 44.50 恰好一半，进位）；100（100.00 → 0.50 → 1.00，即 100 分） |
| `union_fee_follows_both_rounding_settings` | 经费舍去：890_000；经费向上：890_000、889_000；基数舍去：889_500；基数向上：889_499 | 44_000；45_000、45_000；44_000；45_000 |
| `union_fee_does_not_round_to_cents_in_between` | 比例 0.0055、基数 809_000（乘积 44.495 元） | 44_000（先取整到分再到元会是 45_000） |
| `union_fee_on_a_negative_base` | −345_678（−3,456.78）；−65_500（−655.00） | −17_000；−300 |
| `union_fee_rejects_a_negative_ratio` | 比例 −0.1 | `Err`，`field == Some("union_fee")` |
| `round_item_follows_the_item_setting` | `Cent` 123_456；`Yuan(HalfUp)` 123_456、123_440、123_450；`Yuan(Floor)` 123_456；`Yuan(Ceil)` 123_401；`TenYuan(HalfUp)` 885_432；`TenYuan(Floor)` 885_499；`TenYuan(Ceil)` 885_001 | 123_456；123_500、123_400、123_500；123_400；123_500；885_000；885_000；886_000 |

### 4.6 payroll_run（WP7）

**夹具**（全部编造；金额单位分）：

- `items()`：总纲 3.4 的 25 个预置项目，默认属性。`period(employees)`：`month = pay(2027, 3)`、`tax_period = tax(2027, 4)`、`items()`、`reference_rules()`。
- 乙（`EmployeeId(2)`，工号 T0002）：年薪制 360,000.00，整月在职；考勤扣款 300.00、驻村补贴 500.00；代扣养老 800.00、代扣其他单位养老 100.00、代扣失业 20.00、代扣医疗基本险 100.00、大病医疗 1.00、代缴公积金 1,234.56；专项附加扣除 2,000.00；`history` 全零，认领月份。
- 甲（1，T0001）：年薪制 180,000.00；代扣养老 800.00、失业 20.00、医疗基本险 100.00、大病 1.00、公积金 1,234.56；专项附加扣除 2,000.00。乙比甲多考勤扣款、驻村补贴、其他单位养老。
- 丙（3，T0003）：固定月金额 3,000.00；养老 800.00、失业 20.00、医疗基本险 100.00、大病 1.00、公积金 300.00；没有扣除记录。
- 丁（4，T0004）：固定月金额 1,500.00；养老 800.00、失业 20.00、医疗基本险 100.00、大病 1.00、公积金 1,234.56。
- 戊（5，T0005）：有名单口径、`standard` 是 `None`。己（6，T0006）：`included = false`，`tax` 按服务层的做法整个装配成零（`history` 全零、`sibling = None`、`already_withheld_cents = 0`、`claims_month = true`、`extra_deduction_cents = 0`，3.1 节）。
- 取一行：`fn line_of(output: &PeriodOutput, id: EmployeeId) -> &PayLineResult`（按 `employee_id` 找）；取数：`line.amounts["gross_pay"]`。
- 调整记录的夹具：`fn adj(id: i64, amount_cents: i64, tax_method: TaxMethod) -> AdjustmentInput`——种类一次性发放、名目按计税方式给（不计税时是 `Reissue`，否则 `None`）、`in_gross` 和 `in_union_base` 都是 `false`；用例里要补发、补扣、税款差额或者要勾选时，只改那一个字段。

**整行的期望值**。没写的列同上一行；"—" 表示 `amounts` 里没有这个键。

| 用例 | 在乙的基础上改什么 | `fixed_wage` | `advance_performance` | `gross_pay` | `social_total` | `income_tax` | `deduction_total` | `after_tax` | `union_fee` | `net_pay` |
|---|---|---|---|---|---|---|---|---|---|---|
| L1 乙 | 不改 | 1_200_000 | 540_000 | 1_760_000 | 225_600 | 25_332 | 250_932 | 1_509_068 | 7_500 | 1_501_568 |
| L2 甲 | | 600_000 | 270_000 | 870_000 | 215_600 | 0 | 215_600 | 654_400 | 3_300 | 651_100 |
| L3 丙 | | — | — | 300_000 | 122_100 | 0 | 122_100 | 177_900 | 900 | 177_000 |
| L4 丁 | | — | — | 150_000 | 215_600 | 0 | 215_600 | −65_600 | −300 | −65_300 |
| L5 乙 + 补发 10,000.00，并入当月、不计入应发 | `adj(31, 1_000_000, Merged)`，`kind = BackPay` | 1_200_000 | 540_000 | 1_760_000 | 225_600 | 55_332 | 280_932 | 1_479_068 | 7_400 | 2_471_668 |
| L6 同上，补发勾了"计入应发" | L5 那一笔，`in_gross = true` | 1_200_000 | 540_000 | 2_760_000 | 225_600 | 55_332 | 280_932 | 2_479_068 | 12_400 | 2_466_668 |
| L7 乙 + 退票重发 5,000.00、补扣欠扣 −200.00，都不计税 | `adj(41, 500_000, None)`（`kind = BackPay`、`category = Reissue`）、`adj(42, −20_000, None)`（`kind = BackDeduct`、`category = Arrears`） | 1_200_000 | 540_000 | 1_760_000 | 225_600 | 25_332 | 250_932 | 1_509_068 | 7_500 | 1_981_568 |
| L8 乙，R 按扣缴端的数改成 300.00 | `overrides` 里 `("income_tax", 30_000)` | 1_200_000 | 540_000 | 1_760_000 | 225_600 | 30_000 | 255_600 | 1_504_400 | 7_500 | 1_496_900 |
| L9 乙，工会经费基数取应发工资 | `pay.union_base = "gross"` | 1_200_000 | 540_000 | 1_760_000 | 225_600 | 25_332 | 250_932 | 1_509_068 | 8_800 | 1_500_268 |
| L11 甲，2027-03-15 入职 | `employed = Some((03-15, 03-31))`；没有扣除记录 | 358_621 | 161_379 | 520_000 | 215_600 | 0 | 215_600 | 304_400 | 1_500 | 302_900 |
| L12 乙，同一税款所属期的第二笔 | `history` 的月份数 1、其余 0；`sibling = Some(NORMAL)`；`already_withheld_cents = 25_332`；`claims_month = false`；`extra_deduction_cents = 0`（本期的 2,000.00 已由第一笔认领，在 `sibling` 里） | 1_200_000 | 540_000 | 1_760_000 | 225_600 | 46_332 | 271_932 | 1_488_068 | 7_400 | 1_480_668 |
| L12b 乙，同一期的第二笔，扣除记录在第一笔封账之后才登记 | `history` 的月份数 1、其余 0；`sibling = Some((1_760_000, 215_600, 0))`；`already_withheld_cents = 31_332`；`claims_month = false`；`extra_deduction_cents = 200_000`（补认领） | 1_200_000 | 540_000 | 1_760_000 | 225_600 | 40_332 | 265_932 | 1_494_068 | 7_500 | 1_486_568 |
| L12c 乙，同一期的第二笔，前一笔不计发 | `history` 的月份数 1、其余 0；`sibling = Some((0, 0, 0))`；`already_withheld_cents = 0`；`claims_month = false`；`extra_deduction_cents = 200_000`（前一笔没有认领，不算"认领过"） | 1_200_000 | 540_000 | 1_760_000 | 225_600 | 25_332 | 250_932 | 1_509_068 | 7_500 | 1_501_568 |
| L13 乙，带期初累计数 | `history = hist(10_000_000, 1_200_000, 1_000_000, 120_000, 5)` | 1_200_000 | 540_000 | 1_760_000 | 225_600 | 242_440 | 468_040 | 1_291_960 | 6_500 | 1_285_460 |
| L14 丙，当月 15 日起内退 | `employed = Some((03-15, 03-31))` | — | — | 179_310 | 122_100 | 0 | 122_100 | 57_210 | 300 | 56_910 |
| L15 乙，手工项全空、没有扣除记录 | | 1_200_000 | 540_000 | 1_740_000 | 0 | 37_200 | 37_200 | 1_702_800 | 8_500 | 1_694_300 |
| L16a 乙，公积金录 1,234.40 | | 1_200_000 | 540_000 | 1_760_000 | 225_500 | 25_335 | 250_835 | 1_509_165 | 7_500 | 1_501_665 |
| L16b 乙，公积金录 1,234.50 | 整行和 L1 相同 | 1_200_000 | 540_000 | 1_760_000 | 225_600 | 25_332 | 250_932 | 1_509_068 | 7_500 | 1_501_568 |
| L18 甲，按日历天数折算（17/31） | `pay.proration_basis = "calendar_days"`；没有手工项、没有扣除记录 | 329_032 | 148_065 | 477_097 | 0 | 0 | 0 | 477_097 | 2_400 | 474_697 |
| L19 甲，2027-03-20 离职 | `employed = Some((03-01, 03-19))`；没有手工项、没有扣除记录 | 413_793 | 186_207 | 600_000 | 0 | 3_000 | 3_000 | 597_000 | 3_000 | 594_000 |
| L20 乙，L5 的补发勾了"计入工会经费基数" | L5 那一笔，`in_union_base = true` | 1_200_000 | 540_000 | 1_760_000 | 225_600 | 55_332 | 280_932 | 1_479_068 | 12_400 | 2_466_668 |
| L21 乙 + 税款差额 +500.00（退还多扣的税款） | `adj(51, 50_000, None)`，`kind = TaxDifference`、`category = RefundTax` | 1_200_000 | 540_000 | 1_760_000 | 225_600 | 25_332 | 250_932 | 1_509_068 | 7_500 | 1_551_568 |
| L21b 乙 + 税款差额 −300.00（补收少扣的税款） | `adj(52, −30_000, None)`，`kind = TaxDifference`、`category = CollectTax` | 1_200_000 | 540_000 | 1_760_000 | 225_600 | 25_332 | 250_932 | 1_509_068 | 7_500 | 1_471_568 |
| L22 乙 + 手工项"企业年金"100.00（`enterprise_annuity`，扣款项、计税属性"其他扣除"、不进应发、不进社保合计） | `items()` 里加这一个项目；`manual` 里录 10_000 | 1_200_000 | 540_000 | 1_760_000 | 225_600 | 25_032 | 250_632 | 1_509_368 | 7_500 | 1_491_868 |

丙、丁、L14 的 `fixed_amount`：300_000、150_000、179_310。乙、甲的 `amounts` 里没有 `fixed_amount`；丙、丁的里面没有 `annual_salary`、`fixed_wage`、`advance_performance`。

**测试函数**（每个函数断言上表对应那一行的全部列，再加上自己说明的那一条）：

| 测试函数 | 输入 | 期望 |
|---|---|---|
| `annual_employee_gets_every_column` | `period(vec![yi()])` | L1；`net_cents == Some(1_501_568)`；`overrides` 空；`problems` 空；`annual_salary == 36_000_000`、`attendance_deduction == 30_000`、`village_allowance == 50_000`、`social_hpf == 123_500`（录入 1,234.56，到元、四舍五入） |
| `monthly_employee_has_only_the_fixed_amount` | `period(vec![bing()])` | L3；`fixed_amount == 300_000` |
| `village_allowance_is_in_gross_and_attendance_is_subtracted` | L1 | `gross_pay == 1_200_000 + 540_000 + 50_000 − 30_000`（默认口径问题 3、4） |
| `other_unit_insurance_is_in_social_total_but_not_in_tax_deduction` | L1；再把 `social_pension_other` 的计税属性改成"税前扣除的三险一金"算一遍 | L1 的 `social_total == 225_600`（含其他单位养老 100.00）；改过之后 `income_tax == 25_032`（专项扣除多 100.00，累计应纳税所得额 8,344.00 × 3%）——没改之前是 25_332，说明 L、N 默认不进专项扣除（问题 6） |
| `merged_back_pay_raises_tax_but_not_gross` | L5 | `gross_pay` 和 L1 一样；`income_tax` 多 30_000（10,000.00 × 3%）；`net_pay` 多 970_100 |
| `merged_back_pay_marked_in_gross_is_not_taxed_twice` | L6 | `income_tax == 55_332`（和 L5 一样）；`gross_pay == 2_760_000` |
| `untaxable_payments_change_net_pay_only` | L7 | `income_tax`、`gross_pay`、`after_tax` 和 L1 一样；`net_pay == 1_509_068 − 7_500 + 500_000 − 20_000` |
| `adjustment_flagged_for_union_base_joins_the_base` | L20 | `union_fee == 12_400`（基数 14,790.68 + 10,000.00 = 24,790.68 → 24,790.00 × 0.5% = 123.95 → 124.00）；`net_pay == 2_466_668`；同一条记录不勾时是 L5 的 7_400 |
| `tax_difference_changes_net_pay_only` | L21、L21b | 两种都只有 `net_pay` 和 L1 不一样：`1_501_568 + 50_000`、`1_501_568 − 30_000`；`income_tax`、`gross_pay`、`union_fee` 和 L1 一样 |
| `manual_other_deduction_item_lowers_tax_but_not_social_total` | L22 | `income_tax == 25_032`（累计应纳税所得额 8,344.00 × 3%，比 L1 少 3.00）；`social_total == 225_600`（不进 Q）；`after_tax == 1_509_368`；`net_pay == 1_491_868`（在实发里扣） |
| `tax_amounts_match_what_step_7_uses` | 对 L1、L5、L6、L7、L22 的输入各算一遍，再取结果里的 `amounts` 调 `tax_amounts`；驻村补贴改成"不计入应发"（计税属性不变）的乙；不计发的己 | 收入依次 1_760_000、2_760_000、2_760_000、1_760_000、1_760_000；专项扣除都是 215_600；手工的其他扣除依次 0、0、0、0、10_000。改过的乙：`gross_pay == 1_710_000`、`net_pay == 1_501_768`，收入还是 1_760_000，所以 `income_tax` 还是 25_332。己三项都是 0 |
| `overridden_tax_is_kept_and_downstream_follows_it` | L8 | `income_tax == 30_000`；`overrides == ["income_tax"]`；`deduction_total`、`after_tax`、`net_pay` 按改过的 R 算 |
| `union_fee_uses_gross_pay_when_configured` | L9 | `union_fee == 8_800`（17,600.00 × 0.5%） |
| `negative_net_pay_is_computed_not_rejected` | `period(vec![ding()])` | L4；`net_cents == Some(−65_300)`；`problems` 空（不是错） |
| `mid_month_joiner_is_prorated` | `period(vec![jia_joiner()])`（L11 的甲） | L11；在职 13 个计薪日，固定工资 3,586.21、预发绩效 1,613.79；个税只认领一个月的减除费用，累计应纳税所得额为负，R 是 0 |
| `second_month_in_the_same_tax_period_pays_the_merged_difference` | L12 | `income_tax == 46_332`（两笔合并 716.64 − 第一笔 253.32） |
| `later_payment_back_claims_deductions_registered_after_the_first_was_closed` | L12b；它的第一笔（`extra_deduction_cents = 0`，其余同 L1） | 第一笔 `income_tax == 31_332`（当时没有扣扣除额：累计应纳税所得额 10,444.00 × 3%）；L12b `income_tax == 40_332`（两笔合并 716.64 − 313.32）；两笔合计 71_664，和 L12 的两笔合计一样——少扣的在这一期补回来了，累计应纳税所得额 23,888.00 也和 L12 一样 |
| `a_later_payment_after_an_unpaid_earlier_one_claims_the_full_deduction` | L12c | 整行和 L1 相同：前一笔不计发，三项都是 0、没认领过扣除额，本期那一个月已经数在 `history.months_employed` 里；本笔 `claims_month = false` 但认领全部 2,000.00，`income_tax == 25_332` |
| `opening_balances_flow_into_the_tax` | L13 | `income_tax == 242_440`（累计应纳税所得额 61,444.00：10% − 2,520.00 − 已预扣 1,200.00） |
| `calendar_day_proration` | L18 | 17/31；`gross_pay == 477_097` |
| `leaver_in_the_month_is_prorated` | L19 | 15/21.75；`income_tax == 3_000`（1,000.00 × 3%） |
| `manual_item_rounding_applies_to_hpf` | L16a、L16b | 1,234.40 → 123_400；1,234.50 → 123_500（恰好一半，进位），整行和 L1 相同 |
| `fixed_monthly_amount_is_prorated_for_a_partial_month` | L14 | `fixed_amount == 179_310` |
| `december_wage_paid_in_january_starts_the_new_tax_year` | 乙，`month = pay(2026, 12)`、`tax_period = tax(2027, 1)`，规则从 2026-01 起生效，`history` 全零 | `income_tax == 25_332`——新一年的第一个税款所属期只扣一个月的减除费用 5,000.00，和 L1 一模一样，不带上一年 12 月的累计 |
| `not_included_employee_is_skipped_and_excluded_from_totals` | `period(vec![ji(), yi()])`；再把己的 `claims_month` 改成 `false`（`sibling` 仍是 `None`）算一遍 | 己那一行 `included == false`、`amounts` 空、`net_cents == None`；不在 `problems` 里；`tax_amounts` 对他三项都是 0；`totals` 等于只有乙一个人的合计。改过之后也不进 `problems`——第 1 步就跳过，"没有认领"的防呆轮不到他（他的 `tax` 本来就该装配成零） |
| `employee_without_standard_goes_to_problems_and_others_still_compute` | `period(vec![wu(), yi()])` | `problems` 里有一条，`employee_id` 是戊，`field == Some("standard")`，文字含"没有现行有效的薪酬标准"；戊那一行 `amounts` 空、`net_cents == None`；乙那一行等于 L1 |
| `negative_manual_deduction_is_a_problem` | 乙的考勤扣款录 −100 | 问题，`field == Some("attendance_deduction")`，文字含"请填正数" |
| `negative_manual_earning_is_a_problem` | 乙的驻村补贴录 −100 | 问题，`field == Some("village_allowance")`，文字含"要扣钱请用扣款项" |
| `separate_tax_method_is_not_supported_yet` | 乙加一笔 `tax_method = separate` 的调整 | 问题，`field == Some("adjustment")`，文字含"单独计税" |
| `tax_difference_must_be_untaxed_and_outside_gross_and_union_base` | 乙加一笔 `kind = TaxDifference`、`tax_method = Merged` 的调整；一笔税款差额勾了 `in_gross` | 两种都是问题，`field == Some("adjustment")`，文字含"税款差额只能是不计税" |
| `untaxed_adjustment_cannot_be_in_gross_or_union_base` | 乙加一笔 `tax_method = None`、`in_gross = true` 的调整；一笔 `in_union_base = true` 的 | 两种都是问题，`field == Some("adjustment")`，文字含"不计税的发放不能勾" |
| `untaxed_adjustment_needs_a_category` | 乙加一笔 `tax_method = None`、`category = None` 的调整 | 问题，`field == Some("adjustment")`，文字含"要选一个名目" |
| `first_tax_period_of_year_must_not_carry_history` | 12 月工资次年 1 月发放的那一份输入，但 `history` 带着上一年的累计（月份数 12、收入 200_000_000） | 问题，`field == Some("tax")`，文字含"第一期"和"从零起算" |
| `claiming_no_month_requires_a_sibling` | 乙 `claims_month = false`、`sibling = None` | 问题，文字含"没有认领" |
| `thirteenth_month_is_a_problem` | 乙 `history.months_employed = 12`、认领月份 | 问题，文字含"超过 12" |
| `reversed_employment_dates_are_a_problem` | 乙 `employed = Some((03-20, 03-15))` | 问题，`field == Some("employed")` |
| `inactive_manual_item_is_ignored` | 把考勤扣款这个项目停用，乙的 `manual` 里仍有 30_000 | 不进问题；`attendance_deduction` 不在 `amounts` 里；`gross_pay == 1_790_000`；`income_tax == 26_232` |
| `duplicate_item_codes_are_a_month_level_error` | `items()` 里再放一个编码 `gross_pay` 的项目 | `calculate` 返回 `Err`，`field == Some("items")` |
| `missing_formula_item_is_a_month_level_error` | 从 `items()` 里去掉 `gross_pay` | `Err`，`field == Some("items")`，文字含"应发工资" |
| `duplicate_employee_is_a_month_level_error` | `period(vec![yi(), yi()])` | `Err`，`field == Some("members")` |
| `missing_rule_is_a_month_level_error` | `rules` 只有 `pay.fixed_ratio` 一条 | `Err`，`field == Some("pay.performance_ratio")`，文字含"还没有设置「绩效比例」" |
| `totals_sum_only_included_lines_that_computed` | `period(vec![yi(), bing(), ding()])`；`period(vec![yi(), jia(), bing()])` | 前者 `totals`：`gross_pay 2_210_000`、`social_total 563_300`、`income_tax 25_332`、`deduction_total 588_632`、`after_tax 1_621_368`、`union_fee 8_100`、`net_pay 1_613_268`；后者：`fixed_wage 1_800_000`、`advance_performance 810_000`、`fixed_amount 300_000`、`gross_pay 2_930_000`、`social_total 563_300`、`income_tax 25_332`、`after_tax 2_341_368`、`union_fee 11_700`、`net_pay 2_329_668` |
| `same_input_gives_the_same_output` | 同一份输入算两遍 | 两个 `PeriodOutput` 相等；`lines` 的顺序和 `employees` 一样 |

### 4.7 snapshot（WP8）

| 测试函数 | 输入 | 期望 |
|---|---|---|
| `encode_and_decode_round_trip` | 乙的 `SnapshotDoc { format: 1, input }`（带 13 天的在职起止、一笔调整、一个 `override`） | `decode(&encode(&doc)?)? == doc`；`employed` 编码成 `["2027-03-15","2027-03-31"]`；调整记录编码成 `{"id":31,"kind":"back_pay","amount_cents":1000000,"tax_method":"merged","category":null,"in_gross":false,"in_union_base":false}`（`kind`、`tax_method`、`category` 用存库文字，`category` 没有时是 `null`） |
| `sample_decodes_with_the_current_format` | `sample-01.json` | `decode` 成功；`format == 1`；`input.employees.len() == 1` |
| `sample_replays_to_the_stored_result` | 样例 + 3.4 节的期望结果 | `Ok(ReplayDiff { matched: true, differences: [] })` |
| `sample_round_trips_through_encode` | `decode(sample)` → `encode` → `decode` | 两次解码的结果相等 |
| `a_changed_manual_item_shows_up_as_differences` | 解码样例，把考勤扣款从 30_000 改成 20_000，重新编码后对原来的期望结果复算 | `matched == false`；`differences` 恰好是六条：`attendance_deduction (30_000 → 20_000)`、`gross_pay (1_760_000 → 1_770_000)`、`income_tax (55_332 → 55_632)`、`deduction_total (280_932 → 281_232)`、`after_tax (1_479_068 → 1_488_768)`、`net_pay (2_471_668 → 2_481_368)`；`union_fee` 不在其中（14,790.00 和 14,890.00 取整后都是 74.00） |
| `a_missing_key_is_reported_as_zero` | 期望结果里去掉 `village_allowance` 这一项 | `matched == false`；有一条 `village_allowance (0 → 50_000)` |
| `a_tampered_result_is_not_matched` | 把期望结果的 `net_cents` 改成 `Some(0)` | `matched == false` |
| `unknown_format_is_rejected_without_guessing` | `{"format":2, …}`、`{"format":0, …}`、不是 JSON 的文字 | `Err`，文字含"格式版本"；坏文字含"认不出" |
| `a_document_with_more_than_one_employee_is_rejected` | `SnapshotDoc` 的 `input.employees` 里两个人 | `decode` 报 `Err` |
| `fields_added_later_default_when_missing` | 从样例的 JSON 里删掉 `overrides`、`employed`、`tax.agent_tax_cents` | 解码成功，三项分别是空、`None`、`None` |
| `replay_fails_when_the_line_no_longer_computes` | 解码样例，加一笔 `tax_method = separate` 的调整 | `Err`，文字含"复算时算不出来"和"单独计税" |
| `a_difference_in_non_amount_fields_is_matched_false` | 期望结果的 `included` 改成 `false`（金额不动） | `matched == false`，`differences` 空 |
| `stored_result_decodes_from_json` | `decode_result(&serde_json::to_string(&expected)?)?` | 等于 `expected` |

### 4.8 二期方案第 8 章"自动检查"点名的边界，各由哪些用例盯住

| 点名的边界 | 用例 |
|---|---|
| 收入为 0 | tax `no_income_means_no_tax`；calculate L2、L3（收入不到减除费用，R 是 0） |
| 刚好落在税率档的分界点上 | tax `tax_bracket_boundaries_are_inclusive`、`one_more_yuan_at_the_boundary_follows_the_next_bracket` |
| 纳税年度第一个税款所属期累计重新起算 | tax `first_period_of_a_year_starts_from_zero`；calculate `december_wage_paid_in_january_starts_the_new_tax_year`、`first_tax_period_of_year_must_not_carry_history`；服务层装配的那一半在 `service.md`（期初数只加一次、第一期不带上一年的累计） |
| 12 月工资次年 1 月发放 | 同上一行；pay_model `tax_period_knows_its_year_and_first_period`；pay_rule `default_pay_date_handles_month_ends_and_year_ends` |
| 同一税款所属期发两笔时减除费用只计一次 | tax `second_payment_in_the_same_period_is_merged`、`merging_claims_the_deduction_once`、`a_later_payment_does_not_add_a_month`；calculate L12、L12b（第一笔封账之后才登记的扣除由第二笔补认领） |
| 两个月的专项扣除都计入累计 | tax `merging_counts_every_payment_social_deduction`、`the_next_period_carries_both_social_deductions` |
| 月中入职的折算 | payroll `proration_by_paid_days`、`prorated_ratio_rounds_only_at_the_end`、`ratio_rounding_carries_at_exactly_half_a_cent`；calculate `mid_month_joiner_is_prorated`；tax `mid_month_joiner_claims_one_month` |
| 累计应纳税所得额为负 | tax `negative_taxable_base_is_not_taxed`；calculate L2、L11 |
| 取整的进位 | money 全部；payroll `ratio_rounding_carries_at_exactly_half_a_cent`、`union_fee_rounds_the_base_then_the_fee`、`union_fee_does_not_round_to_cents_in_between`；tax `tax_is_rounded_to_cents_half_away_from_zero`；calculate `manual_item_rounding_applies_to_hpf`（1,234.50 进到 1,235.00） |
| 实发为负 | calculate `negative_net_pay_is_computed_not_rejected`；payroll `union_fee_on_a_negative_base`；money `round_to_multiple_half_up_on_negative_numbers` |
| 固定月金额的折算 | payroll `monthly_amount_is_prorated_by_the_same_factor`、`monthly_amount_rounds_only_at_the_end`；calculate L14 |
| 一次性发放并入当月 | calculate `merged_back_pay_raises_tax_but_not_gross`、`merged_back_pay_marked_in_gross_is_not_taxed_twice`；快照样例 |
| 退票重发后累计收入不变 | calculate `untaxable_payments_change_net_pay_only`（R 和 L1 相同）；服务层 `pay_adjustments` 的那一条在 `service.md`（作废后 R、V 恢复） |
| 1 月发放的 12 月工资表用旧的比例和旧的基数，2 月发放的 1 月工资表用新的 | pay_rule `resolve_reads_each_rule_by_its_own_month`（"基数"是社保的参数，第 2 步才加；这里盯的是按月份取值这条规则本身） |

## 五、留给施工时决定的细节

### 5.1 本分册先按"暂按这样"写、施工时要确认的口径和做法

前七条是业务口径，要使用者点头（答复不同时多数只改数据或改一处判断）；后面是技术上的做法，评审可以推翻。

| # | 事情 | 本分册暂按 | 不这样时要改什么 |
|---|---|---|---|
| 1 | 名单口径（`pay_member.pay_method`）和现行薪酬标准的发法对不上 | `standard_for` 报错，提示"重新取名单"（2.4） | 改成以薪酬标准为准并自动更新名单口径：改 `standard_for` 的第 4 步和服务层的取名单 |
| 2 | 固定月金额的人有没有"年度薪酬"这一格（E 列） | 没有，导出留空（2.10 第 2 步）；内退（待岗）人员另出一张表，本来就不进这张表 | 要显示"月金额 × 12"之类：改 `calculate` 第 2 步 |
| 3 | `pay.holidays` 没有版本时算不算"缺参数" | 当空清单，不报错（2.3）——总纲修订版已采纳进 3.3、3.5 | — |
| 4 | 税后工资为负时工会经费的基数是负数 | **已定：基数不大于 0 时经费是 0**（使用者 2026-12-26 答复"负数时按 0"；2.7）。`union_fee` 里加了一条判断，测试、示例数据和第 1、2 步说明里的期望值当天都改过了 | — |
| 5 | 工会经费乘比例之后先不先取整到分 | 不先取整，直接取整到元（2.7）；默认参数下两种做法结果一样 | 要先取整到分：`union_fee` 第 4 步改成先 `decimal_to_cents` 再 `round_to_multiple`，并改掉对应的测试 |
| 6 | "向下""向上"对负数是哪个方向 | 负无穷、正无穷（2.2）；金额非负时就是"舍去角分""见角进元" | 要"向零"：改 `round_to_multiple` 的 `Floor` / `Ceil`，问题 5 的答复要问清 |
| 7 | 周末补班日算不算在职计薪天数 | 不算（2.5），和月计薪天数 21.75 的算法一致 | 要算：`paid_days` 加一个"补班日清单"参数（新增规则键，先改总纲 3.5） |
| 8 | 税额取整到分的办法 | 四舍五入、五也进位（2.9）；公告没写 | 并行核对时发现扣缴端不是这样：`tax_on_cumulative` 第 5 步换舍入方式 |
| 9 | 枚举 `parse` 认不出文字时的兜底 | 表 1.1 | 按评审意见逐个改，测试跟着改 |
| 10 | 比例的上限 | 1（2.3） | 有超过 100% 的比例：改 `parse_ratio` 和 `validate_rule` |
| 11 | 手工项的"其他扣除"计税属性、"计入工会经费基数"属性怎样参与 | 其他扣除加进当期的其他扣除；计入工会经费基数的发放项加基数、扣款项减基数（2.10 第 7、9 步）。调整记录按 `in_gross`、`in_union_base` 走同一规则（总纲 3.3 第 9 步修订版） | 口径不同：改 `calculate` 对应的步骤 |
| 12 | 扣款项同时勾"计入应发"和"计入社保合计" | 会在 J 和 Q 里各减一次；建议保存工资项目时用 `pay_model::check_item_attrs` 拦住（1.3 节） | 不拦：去掉这个函数，手册里写清楚 |
| 13 | 日期、年月怎样进快照 | 3.2 节：字段上用文本适配，给 `YearMonth`、`PayMonth`、`TaxPeriod` 手写 serde 实现——总纲修订版已采纳（不改 `dates.rs`、不开 jiff 的 `serde` 特性） | — |
| 14 | 共用的测试夹具放在哪 | 各模块自己的 `tests` 里 | 抽成公共模块要改 `lib.rs`（WP1 的文件），由 WP1 决定 |
| 15 | "奖金单独计税"的算法 | 第 1 步不做，出现即报错（2.12） | 问题 2 答复"单独计税、且在启用之后"时按追加包做 |
| 16 | 结构化参数的值文本里金额、日期只认字符串 | 写成 JSON 数字的一律算格式不对，不替它转（2.3） | 要宽容：行的结构体改成接受字符串或数字，并补测试 |

### 5.2 总纲契约里对不上的地方：第一版 14 条的裁定，和现在还开着的口子

第一版在这里列了 14 条契约对不上的地方。总纲修订版第八章（8.3）逐条裁定了，本分册已经照着回改——下表最后一栏是现在的写法在哪一节。对照修订版又发现三处（第 15～17 条），总纲 8.7 也裁定了，接在后面。本分册没有改总纲。

| # | 问题（第一版提的） | 总纲修订版的裁定（`docs/phase2-dev-plan.md` 8.3） | 本分册现在的做法 |
|---|---|---|---|
| 1 | `PeriodInput` 的字段按现有代码不能全部派生 serde（`jiff::civil::Date`、`YearMonth`、`define_id!` 的编号类型） | 采纳：`Date`、`YearMonth`（连带 `PayMonth`、`TaxPeriod`）用文本适配，`define_id!` 加派生（WP1）；不改 `dates.rs`、不开 jiff 的 `serde` 特性，根 `Cargo.toml` 不动（总纲 2.6、3.2） | 1.1、3.2 节，不变 |
| 2 | 被按扣缴端的数改过的 R 没有进 `calculate` 的入口 | 采纳：`EmployeePayInput.overrides: Vec<(String, i64)>`（总纲 3.3） | 1.2 的签名；2.10 第 7 步采用它，去掉了原来"看 `manual` 里有没有 `income_tax`"的临时做法 |
| 3 | 税表的类型排在 `tax.rs` 名下，WP3 却要先用 | 采纳：三个类型定义在 `pay_rule.rs`（WP3），`tax.rs` 里 `pub use`（总纲 3.3） | 1.2 |
| 4 | 调整记录勾了"计入应发"会不会重复计算 | 采纳本分册的读法：第 7 步、第 10 步只加**不计入应发**的（总纲 3.3） | 2.10 第 5、7、10 步；测试 L5、L6 |
| 5 | `TaxHistory` 的注释和同期第二笔的算法对不上 | 采纳：注释改成"本期之前"、`months_employed` 含本期已认领的月份（总纲 3.3） | 1.2 照抄新注释；2.9、3.1 第 5 条 |
| 6 | `PeriodOutput` 没有提醒的栏目 | 采纳：不加字段，服务层按 `net_cents < 0` 生成提醒（总纲 3.3 第 11 步） | 2.13，不变 |
| 7 | `AdjustmentInput` 没有带"是否计入工会经费基数" | 采纳，加字段：`in_union_base`；第 9 步按手工项的同一规则算，界面上的勾选框保留（总纲 3.3） | 1.2 的签名；2.10 第 9 步从"补差一律不进基数"改成按 `in_union_base` 算；测试 L20 |
| 8 | `PayAdjustment.category` 的领域类型表达不了"没有名目" | 采纳：`Option<NoTaxCategory>`（总纲 3.1.7、`AdjustmentInput`） | 1.2 |
| 9 | 总纲 2.6 的快照清单里有"扣除记录"，`PeriodInput` 里只有月合计 | 采纳本分册的做法：只存本笔认领的扣除额合计，记录清单不进快照（总纲 2.6） | 3.2 |
| 10 | `ReplayDifference` 只能表达金额差异 | 部分采纳：领域层的 `ReplayDifference` 不变；`ReplayReport` 加 `notes`，差异条目改成带工号、姓名、项目名称的 `ReplayMismatch`（总纲 3.6）。计不计发、改过的 R、备注不一样只计入人数、写进 `notes` | 3.3 节"服务层只认 `matched`"不变 |
| 11 | 总纲 WP11 验收里的公积金例子和 3.4 的预置属性对不上 | 采纳：验收改成"填 1,234.40 存成 1,234.00、填 1,234.56 存成 1,235.00"，3.4 写明四舍五入 | 4.5、4.6 的测试不变（本来按四舍五入写的） |
| 12 | `calculate` 什么时候整月报错、什么时候只是一个人的问题，总纲只列了一部分 | 采纳：总纲 3.3 写全四条整月的检查；`DomainError.field` 的取值照本分册 1.4 | 2.10、1.4，不变 |
| 13 | `pay.holidays` 既"缺哪一项就报错"又"参考值为空" | 采纳：没有任何版本时当成空清单（总纲 3.3 的 `resolve`、3.5） | 2.3 |
| 14 | 封账后才发现税额差异，"把这个月的已预扣税额按扣缴端的数记"在契约里没有落点 | 采纳：新增 `AdjustmentKind::TaxDifference`（总纲 3.1.7、补充口径 C）；装配方法写进 WP9、WP15 的验收 | 1.2、2.12 的"税款差额"一段、3.1 的"税款差额"一段、2.10 第 10 步；测试 L21、L21b |

**第 2 轮对照修订版提出的三处（第 15～17 条），总纲 8.7 也都裁定了：**

| # | 问题（第 2 轮提的） | 总纲的裁定（`docs/phase2-dev-plan.md` 8.7） | 本分册现在的做法 |
|---|---|---|---|
| 15 | `pay.close_change_ratio` 缺版本时算不算缺参数。它在 `PayRuleSet` 里、由 `resolve` 取，而"缺哪一项就报错"当时只给 `pay.holidays` 开了口子——照字面做，正式库的使用者没点"填入"就整月算不出工资 | **已采纳**（评审意见 3、"领域 5.2-15"）：选"没有版本时取参考值 0.10"这一支，作为 `resolve` 的第二个例外；`close_check` 用的阈值取自同一个月 `resolve` 的结果；3.5 的那一行、WP3 的验收都写了 | 2.3 的 `resolve` 第 3 步改成四个分支（空清单、取参考值、`month_paid_days` 可缺、其余报错），`resolved_versions` 写明缺省取参考值的两个键不在返回的表里；测试 `resolve_allows_a_missing_close_change_ratio` |
| 16 | 公开"按属性求三项"的函数，免得 `calculate` 第 7 步和服务层装配 `history` 把同一个定义写两处（也是服务分册 3.4 的请求） | **已采纳，用本分册的签名**：3.3 加 `payroll_run::tax_amounts(items, adjustments, amounts) -> Result<TaxPeriodAmounts, DomainError>`，第 7 步写明用它，WP7、WP9 的验收各加一例。按人、三个参数的写法才能拿一份快照里"一个人"的输入去调，正是服务层装配时要用的 | 签名在 1.2（和总纲逐字一致），定义在 2.10 第 7 步，测试在 4.6 |
| 17 | `calculate` 第 7 步对调整记录的防呆，总纲当时只写了"单独计税"一条 | **已采纳**：3.3 第 7 步写全四条（单独计税；税款差额的计税方式和两个勾选；别的不计税记录的勾选；不计税没有名目），都进 `problems`、`field` 是 `adjustment`，WP7 的验收加一例；保存时的校验（3.6）照旧要有 | 2.10 第 7 步的四条不变 |

### 5.3 未核实的事项

- 预扣率表、减除费用标准、专项附加扣除标准的现行有效值，月计薪天数 21.75 的依据：都是二期方案编写时核对的，本次没有重新核对（总纲 1.6 第 3、7 条）。参考值只给"填入"按钮用。
- `Decimal::from_str_exact` 对 `NaN`、`1e-2` 这类写法的行为：没有查，`parse_ratio` 的测试里不写它们；施工时如果要支持或要拒绝，先写个测试试。
- 开 jiff 的 `serde` 特性会不会动 `Cargo.lock`：`Cargo.lock` 里已经有 `serde_core 1.0.229`（`serde` 自己带进来的），jiff 1.1.0 的 `serde` 特性依赖的也是它（本机源码 `jiff-1.1.0/Cargo.toml:103`、`:169`），照理不会新增包；**没有运行 cargo 验证**。总纲修订版定了不开（8.3 第 1 条），这一条只留作记录。
- `Date::strptime("%Y-%m-%d", …)`（本机源码 `jiff-1.1.0/src/civil/date.rs:1931`）对不补零的写法（`2027-2-6`）认不认：没有查。`parse_holidays` 不依赖它——认出来之后还要求 `format_day` 写回去和原文一样（2.3）。
- `#[serde(deny_unknown_fields)]`、金额栏位写成 JSON 数字时 `serde_json` 报什么错：按 serde 的常规行为写的，**没有用 cargo 验证**；4.3 里期望"格式"的几个断言第一次跑时要盯住。
- 税款差额的名目和符号对不对得上（退还多扣为正、补收少扣为负）：总纲放在服务层保存时拦（3.6 `save_adjustment`），`calculate` 的防呆不查这一条（2.10 第 7 步只查计税方式和两个勾选）。
- rust_decimal 除不尽时的截断方式：没有查它的源码；2.1 节的结论（截断不影响取整到分）不依赖这个方式。
- 公积金"取整"是哪一种（问题 5）、考勤扣款填正数还是负数（问题 4）、任职受雇月份数不计发的月份算不算（补充口径 A）等口径：都还是默认口径（总纲 1.4）。
- 本文的期望值只经过仓库外的脚本验算（第 2 轮新增的 L12b、L20、L21、L21b、L22 和 `tax_amounts` 的那几组，第 3 轮新增的 L12c 也一样），**没有一个是 Rust 测试跑出来的**；单元测试第一次跑通之前，"实现和期望一致"这句话不成立。

