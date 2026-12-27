//! 界面用的展示结构（二期开发方案 3.6；存储与服务分册 3.5、3.6）：工资各页面从服务层拿到的数据都在这里。
//!
//! 原则（二期开发方案 1.5 第 10 条）：界面上要显示的文字（姓名、原因名称、项目名称、日期）由服务层翻译好再交出去，
//! 界面不做"拿编号去对名称"的事，也不自己算任何一格。字段名、类型和含义以二期开发方案 3.6 为准，
//! 这里只做声明；字段怎么填写在各用例里（`pay/` 下的各个文件）。

use std::collections::BTreeMap;
use std::path::PathBuf;

use hr_domain::DomainError;
use hr_domain::civil::Date;
use hr_domain::dates::YearMonth;
use hr_domain::model::{DepartmentId, EmployeeId};
use hr_domain::pay_model::{
    AdjustmentKind, EnrollStatus, JoinSource, NoTaxCategory, PayAdjustment, PayItem, PayMethod,
    PayMonth, PayPeriodId, PayRule, PeriodStatus, SalaryStandard, SocialArrearsId, SocialBase,
    SocialBaseId, SocialEnrollment, SocialEnrollmentId, SocialKind, TaxDeduction, TaxMethod,
    TaxPeriod,
};
use serde::{Deserialize, Serialize};

// ---------- 工资月份与名单 ----------

/// 工资表页头的月份信息（`pay_periods`、`PayrollView.period`）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PayPeriodView {
    /// 工资月份。
    pub month: PayMonth,
    /// 计划发放日期；封账后就是封账时填的日期。
    pub planned_pay_date: Date,
    /// 实际发放日期；封账后更正过才有。
    pub actual_pay_date: Option<Date>,
    /// 税款所属期。
    pub tax_period: TaxPeriod,
    /// 编辑中 / 已封账 / 已作废。
    pub status: PeriodStatus,
    /// 最近一次计算的时间（`YYYY-MM-DD HH:MM:SS`）；没算过为 `None`。
    pub calculated_at: Option<String>,
    /// 封账的时间、操作人；没封账是空串。
    pub closed_at: String,
    pub closed_by: String,
    /// 名单人数（含不计发的）。
    pub member_count: usize,
    /// 作废原因、作废的时间和操作人；没作废过是空串。
    pub void_reason: String,
    pub voided_at: String,
    pub voided_by: String,
}

/// 新建月份对话框的预填值（`next_period_defaults`）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PeriodDefaults {
    /// 下一个工资月份。
    pub month: PayMonth,
    /// 按发薪日带出的计划发放日期；没设发薪日时为 `None`（界面上让使用者直接填日期）。
    pub pay_date: Option<Date>,
    /// 按计划发放日期带出的税款所属期。
    pub tax_period: Option<TaxPeriod>,
}

/// 名单里一个人的工号和姓名（重新取名单的报告）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MemberLabel {
    pub employee: EmployeeId,
    pub employee_no: String,
    pub name: String,
}

/// 重新取名单的结果（`refresh_members`）。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct MemberRefresh {
    /// 这次新带进名单的人。
    pub added: Vec<MemberLabel>,
    /// 不再符合条件、置成"不在名单里"的人（行没有删除，手工项还在）。
    pub removed: Vec<MemberLabel>,
    /// 之前被移出、这次又符合条件回到名单的人。
    pub reactivated: Vec<MemberLabel>,
    /// 之前关掉计发、这次仍然关着的人数（开关保留）。
    pub kept_off: usize,
    /// 这次置成"不在名单里"的行数（和 `removed` 对应）。
    pub deactivated: usize,
}

/// 名单差异里的一行（`member_diff`）：这个人为什么在名册里却不在名单里，或者反过来。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiffRow {
    pub employee: EmployeeId,
    pub employee_no: String,
    pub name: String,
    /// 档案上现在的在岗状态名称。
    pub status: String,
    /// 解释：借调出去 = 不计发 + 原因……；解释不了时是空串。
    pub explanation: String,
}

/// 在职名册和这个月名单的两份差异（`member_diff`）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MemberDiff {
    pub month: PayMonth,
    /// 在职名册里有、名单里没有的人。
    pub in_roster_not_paid: Vec<DiffRow>,
    /// 名单里有、在职名册里没有的人。
    pub paid_not_in_roster: Vec<DiffRow>,
    /// 两边都有、但计发开关和原因对不上规则的人。
    pub unexplained: Vec<DiffRow>,
}

// ---------- 工资表 ----------

/// 使用者改一格的请求（`preview_entries`、`set_entries`）：金额项给原文，文字项给内容。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EntryChange {
    pub employee: EmployeeId,
    /// 工资项目的编码。
    pub item_code: String,
    /// 使用者填的原文（如 `1,234.40`），由服务层解析；清空一格是 `None`。
    pub amount_text: Option<String>,
    /// 文字项（备注）的新内容；金额项为 `None`。
    pub text: Option<String>,
}

/// 改动从哪来；只用来记日志。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EntrySource {
    /// 双击改一格。
    Single,
    /// 从 Excel 整块粘贴。
    Pasted,
    /// 按模板导入文件。
    Imported,
}

/// 预览里的一格：将要写成什么、旧值是什么、有没有问题。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PreviewCell {
    pub employee: EmployeeId,
    pub employee_no: String,
    pub name: String,
    pub item_code: String,
    /// 工资项目当前的名称（列名）。
    pub item_label: String,
    /// 金额项的旧值、新值（单位"分"）；没填为 `None`。
    pub old_cents: Option<i64>,
    pub new_cents: Option<i64>,
    /// 文字项的旧文、新文。
    pub old_text: Option<String>,
    pub new_text: Option<String>,
    /// 这一格按项目的取整方式取整过。
    pub rounded: bool,
    /// 这一格的问题（说清"哪一项、为什么、怎么改"）；没有问题是 `None`。
    pub problem: Option<String>,
}

/// 改手工项的预览（`preview_entries`、`preview_sheet_import`）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EntryEditPreview {
    /// 校验之后要写的那一份（去重后的）；确认后原样交给 `set_entries`。
    pub changes: Vec<EntryChange>,
    pub cells: Vec<PreviewCell>,
    /// 有问题的格数；不为 0 时整批不写。
    pub error_cells: usize,
    /// 按项目的取整方式取整过的格数。
    pub rounded_cells: usize,
    /// 涉及的人数。
    pub employees: usize,
}

/// 写入手工项之后的报告（`set_entries`）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EntryEditReport {
    /// 写入并自动重算之后的页面数据。
    pub view: PayrollView,
    /// 写了几格。
    pub written: usize,
    /// 按项目的取整方式取整过的格数。
    pub rounded_cells: usize,
    /// 改动从哪来（和传入 `set_entries`的一样）。
    pub source: EntrySource,
}

/// 工资表的一行（`PayrollView.lines`）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PayLineView {
    pub employee_id: EmployeeId,
    pub employee_no: String,
    pub name: String,
    /// 取名单时算出的"这个月月末所在的部门"的名称。
    pub department: String,
    /// 身份证号，只有掩码（页面上不显示完整号码）。
    pub id_number_masked: String,
    /// 本月是否计发。
    pub included: bool,
    /// 不计发的原因名称（库里存的是字典编码，服务层翻译过）；计发的人是空串。
    pub off_reason: String,
    /// 不计发的补充说明。
    pub off_note: String,
    /// 名单口径（按哪一种发法）。
    pub pay_method: PayMethod,
    /// 这一行怎么进的名单：按规则带出 / 手工加入（"移出名单"只对手工加入的行开放）。
    pub joined_by: JoinSource,
    /// 项目编码 → 生效的金额（单位"分"）；没填的格、这个人没有的项目不在里面。
    pub amounts: BTreeMap<String, Option<i64>>,
    /// 项目编码 → 系统自己算的数；只有被按扣缴端的数改过的格才和 `amounts` 不同。
    pub system: BTreeMap<String, Option<i64>>,
    /// 文字项（备注）：项目编码 → 内容。
    pub texts: BTreeMap<String, String>,
    /// 被手工改过的计算项的编码（第 1 步只有 `income_tax`）。
    pub overrides: Vec<String>,
}

/// 工资表页面的全部数据（`payroll`）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PayrollView {
    pub period: PayPeriodView,
    /// 当时的工资项目（含停用的：已封账月份里后来停用的项目照库里存的格显示）。
    pub items: Vec<PayItem>,
    pub lines: Vec<PayLineView>,
    /// 合计行：只加"计发"的人。
    pub totals: BTreeMap<String, i64>,
    /// 算不出来的人（每条带工号、姓名，文字能直接显示）。
    pub problems: Vec<PayProblemView>,
    /// 提醒：实发为负的行、同一月两段在职的人。
    pub warnings: Vec<PayWarningView>,
    /// 结果不是最新的：没算过，或者算完之后输入（薪酬标准、扣除记录、参数……）又改了。
    pub needs_recalc: bool,
    /// 和本月落在同一个税款所属期的别的工资月份（任何状态），给页面一句提示用。
    pub shared_tax_periods: Vec<PayMonth>,
    /// 本月已登记的补差净额：员工编号 → 一次性发放、补发补扣、税款差额之和（单位"分"）。
    pub adjustment_net: BTreeMap<EmployeeId, i64>,
}

/// 算不出来的人（页面上当"算不出来"显示）。文字是能直接显示的一句。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PayProblemView {
    pub employee: EmployeeId,
    pub employee_no: String,
    pub name: String,
    pub message: String,
}

/// 提醒的种类。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WarningKind {
    /// 实发工资为负（社保之外的原因，要手工处理）。
    NegativeNet,
    /// 同一个月里两段在职（离开又复职），按第一段算。
    SplitEmployment,
    /// 实发为负是社保个人部分工资不够扣造成的，差额已自动记成欠款（单位垫付中），
    /// 之后月份自动补扣。这一行不用填处理说明、不拦封账（二期第 2 步开发方案 1.4.4）。
    ArrearsCharged,
    /// 本月按这个人名下的欠款余额自动补扣了一笔（不计税）：钱从实发里扣了，
    /// 金额在「一次性发放与补差」清单里看（提醒文字本身不带金额）。
    ArrearsRecovered,
}

/// 页面上的一条提醒。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PayWarningView {
    pub employee: EmployeeId,
    pub employee_no: String,
    pub name: String,
    pub kind: WarningKind,
    pub message: String,
    /// 实发为负时是它的实发工资（负数，单位"分"）；别的提醒是 `None`。
    pub net_cents: Option<i64>,
    /// 实发为负的行上已填的手工处理说明；没填为空。
    pub negative_note: String,
}

/// "计算"按钮的报告（`calculate_payroll`）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CalcReport {
    /// 这次计算的时间（`YYYY-MM-DD HH:MM:SS`）。
    pub calculated_at: String,
    /// 进了计算的人数（含不计发的）。
    pub employees: usize,
    /// 其中计发的。
    pub included: usize,
    /// 算不出来的人数。
    pub problems: usize,
    /// 提醒的条数。
    pub warnings: usize,
}

// ---------- 税额核对 ----------

/// 税额核对面板的一行：系统数、库里生效的数、扣缴端数和差额。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TaxCheckRow {
    pub employee_id: EmployeeId,
    pub employee_no: String,
    pub name: String,
    /// 系统现在算出来的数（被按扣缴端的数改过时，和库里生效的数不同）。
    pub system_cents: Option<i64>,
    /// 库里生效的 R。
    pub stored_cents: Option<i64>,
    /// 扣缴端算出的本期税额；没录为 `None`。
    pub agent_cents: Option<i64>,
    /// 差额 = 扣缴端数 − 生效的 R；有扣缴端数而差额不为 0 就是"未处理的差异"。
    pub diff_cents: Option<i64>,
    /// 这个人的 R 被按扣缴端的数改过。
    pub overridden: bool,
}

/// 税额核对面板的数据（`tax_check`）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TaxCheckView {
    pub month: PayMonth,
    pub tax_period: TaxPeriod,
    /// 同一税款所属期里别的工资月份。
    pub siblings: Vec<PayMonth>,
    pub rows: Vec<TaxCheckRow>,
    /// 未处理的差异处数。
    pub unresolved: usize,
}

// ---------- 封账、发放日期、复算 ----------

/// 一个月的人数和合计（封账确认框里"本月""上个月"并排显示）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MonthTotals {
    pub month: PayMonth,
    /// 这个月份现在的状态：上个月还在编辑中时界面要写一句"上个月还没封账，数字还会变"。
    pub status: PeriodStatus,
    /// 名单人数（含不计发的）。
    pub member_count: usize,
    /// 计发的人数。
    pub included_count: usize,
    /// 各项合计（只加计发的人）。
    pub totals: BTreeMap<String, i64>,
}

/// 封账确认框里"本月和上个月"的某一项对比。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TotalChangeRow {
    pub item_code: String,
    pub item_label: String,
    /// 上个月的合计；上个月没有这一项时为 `None`。
    pub last_cents: Option<i64>,
    pub this_cents: i64,
    /// 变化 = 本月 − 上个月；上个月没有这一项时为 `None`。
    pub change_cents: Option<i64>,
    /// 变化的比例，百分数的文字、保留一位小数（如 `12.3%`）；上个月是 0 或没有这一项时为 `None`。
    pub change_ratio: Option<String>,
    /// 变化大：拿取整后的比例和 `pay.close_change_ratio` 比，不小于它；上个月为 0 而本月不为 0 也算。
    pub notable: bool,
}

/// 封账前的检查和确认框要的数据（`close_check`）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CloseCheck {
    pub month: PayMonth,
    /// 拦住封账的原因，每一条是一句能直接显示的话（`field` 都是 `close`）。
    pub blockers: Vec<DomainError>,
    /// 结果不是最新的（算完之后输入又改了）。
    pub needs_recalc: bool,
    /// 税额核对里差额不为 0 的行。
    pub tax_diffs: Vec<TaxCheckRow>,
    /// 计发的人里没录扣缴端税额的人数。
    pub without_agent_tax: usize,
    /// 实发为负的行（含已自动记欠款的：那些行不拦封账，提醒文字注明"已记欠款，单位垫付中"——
    /// 二期第 2 步 1.4.4）。拦不拦按种类分：只有 `NegativeNet` 又没填说明的行拦。
    pub negative_rows: Vec<PayWarningView>,
    pub this_month: MonthTotals,
    /// 上个月（工资月份正好是本月上一个月的那个月份）；不存在或已作废时为 `None`。
    pub previous: Option<MonthTotals>,
    pub changes: Vec<TotalChangeRow>,
    /// 要先封账的月份（同一税款所属期里工资月份在前的、本纳税年度里税款所属期在前的还在编辑中），
    /// 工资月份从小到大、去重；没有就是空的。
    pub must_close_first: Vec<PayMonth>,
    /// 判"变化大"用的阈值，百分数的文字、一位小数；整月算不出来、取不到时为 `None`。
    pub change_threshold: Option<String>,
}

/// 封账的结果（`close_period`）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CloseReport {
    pub month: PayMonth,
    /// 名单人数（含不计发的）。
    pub member_count: usize,
    /// 计发的人数。
    pub included_count: usize,
    pub totals: BTreeMap<String, i64>,
    /// 封账时填的计划发放日期。
    pub planned_pay_date: Date,
    pub tax_period: TaxPeriod,
    /// 税款所属期是不是计划发放日期所在的月。
    pub tax_period_matches_pay_date: bool,
    pub closed_at: String,
}

/// 更正实际发放日期的结果（`correct_pay_date`）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PayDateCorrection {
    pub month: PayMonth,
    pub planned_pay_date: Date,
    /// 更正前的实际发放日期；没更正过为 `None`。
    pub previous_actual: Option<Date>,
    pub actual_pay_date: Date,
    pub tax_period_before: TaxPeriod,
    pub tax_period_after: TaxPeriod,
    pub tax_period_changed: bool,
    /// 归期变了时说明影响的那一句；没变为空。
    pub note: String,
}

/// 复算核对里一处对不上的金额。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReplayMismatch {
    pub employee_no: String,
    pub name: String,
    /// 项目的显示名称。
    pub item_label: String,
    pub stored_cents: i64,
    pub replayed_cents: i64,
}

/// 复算核对的结果（`replay_period`）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReplayReport {
    pub month: PayMonth,
    /// 快照的行数。
    pub rows: usize,
    /// 重算和存的一致的人数。
    pub matched: usize,
    pub mismatches: Vec<ReplayMismatch>,
    /// 整行的问题：快照解码失败、格式版本认不出这类。
    pub notes: Vec<String>,
}

// ---------- 薪酬标准、个税资料、规则、工资项目 ----------

/// 薪酬标准列表的一行：一段标准和这个人的工号、姓名、部门。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SalaryStandardRow {
    pub standard: SalaryStandard,
    pub employee_no: String,
    pub name: String,
    pub department: String,
}

/// 扣除记录列表的一行：记录和这个人的工号、姓名、部门。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TaxDeductionRow {
    pub record: TaxDeduction,
    pub employee_no: String,
    pub name: String,
    pub department: String,
}

/// 期初累计数小向导里的一行：默认的任职受雇月份数和"是否已经录过"。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TaxOpeningDraft {
    pub employee: EmployeeId,
    pub employee_no: String,
    pub name: String,
    pub department: String,
    /// 服务层按入职日期估的任职受雇月份数；只是起点，保存时同样要过领域层的校验。
    pub months_employed_default: u32,
    /// 这一年已经录过期初累计数。
    pub recorded: bool,
}

/// 保存期初累计数之后带回来的提醒（可以保存，要提示）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TaxOpeningWarning {
    pub employee: EmployeeId,
    pub employee_no: String,
    pub name: String,
    pub message: String,
}

/// 保存期初累计数的报告（`save_tax_openings`）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TaxOpeningReport {
    pub written: usize,
    pub warnings: Vec<TaxOpeningWarning>,
}

/// 工资规则页面上一个参数的全部版本和参考值（`pay_rules`）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PayRuleView {
    /// 参数的键。
    pub key: String,
    /// 界面上的名称。
    pub label: String,
    /// 给使用者看的说明。
    pub description: String,
    /// 按哪一种月份取值的名称（工资月份 / 税款所属期）。
    pub scope: &'static str,
    /// "按现行……填入"用的参考值；发薪日两个键没有参考值，是 `None`。
    pub reference: Option<String>,
    /// 按"今天"所在的月份取的那一版；一版都没有为 `None`。
    pub current: Option<PayRule>,
    /// 现行的那一版在库里是旧版程序（v0.1.0）按三个档位存的公积金上下限；只有「公积金缴存基数上下限」
    /// 这一键会是 `true`。这时 `current` 里的值已经是按本月档位定下来的那一个下限（见 `pay::rules::pay_rule_views`），
    /// 编辑器据此从本月另存一版，不改写旧的那一版（它管着更早的月份）。
    pub current_is_legacy: bool,
    /// 没作废的版本。
    pub versions: Vec<PayRule>,
    /// 已作废的版本。
    pub voided: Vec<PayRule>,
}

// ---------- 一次性发放与补差 ----------

/// 补差清单的一行：记录和这个人的工号、姓名。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AdjustmentRow {
    pub record: PayAdjustment,
    pub employee_no: String,
    pub name: String,
    /// 是否程序自动生成的"补扣欠款"记录（二期第 2 步开发方案 1.5：清单里标"系统生成"）。
    /// 手工登记的补差永远是 `false`。
    pub auto: bool,
}

/// 一次给多个人登记同样一笔时的共同内容（`save_adjustments`）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AdjustmentTemplate {
    pub kind: AdjustmentKind,
    /// 带符号，单位"分"：正数是发，负数是扣（补扣由界面取负之后交进来）。
    pub amount_cents: i64,
    pub tax_method: TaxMethod,
    /// 不计税时的名目；别的计税方式下是 `None`。
    pub category: Option<NoTaxCategory>,
    pub in_gross: bool,
    pub in_union_base: bool,
    /// 原因，必填。
    pub reason: String,
    /// 关联的原月份；一次性发放可空，补发、补扣、税款差额必填。
    pub origin_period_id: Option<PayPeriodId>,
}

// ---------- 批量导入 ----------

/// 薪酬标准、扣除记录导入的预览。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SimpleImportPreview {
    pub file_name: String,
    pub sheet: String,
    /// 读到的行数。
    pub rows: usize,
    pub to_insert: usize,
    pub to_update: usize,
    pub to_skip: usize,
    /// 问题：(行号, 说明)。
    pub problems: Vec<(u32, String)>,
    pub has_errors: bool,
}

/// 薪酬标准、扣除记录导入的结果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SimpleImportResult {
    /// 导入之前自动做的备份。
    pub backup: PathBuf,
    pub batch_id: i64,
    pub inserted: usize,
    pub updated: usize,
    pub skipped: usize,
}

/// 扣缴端税额文件里的一行。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AgentTaxRow {
    /// Excel 里的行号。
    pub row_no: u32,
    pub employee: EmployeeId,
    pub employee_no: String,
    pub name: String,
    pub agent_cents: i64,
}

/// 扣缴端税额导入的预览。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AgentTaxImportPreview {
    pub file_name: String,
    /// 对上了名单的行。
    pub rows: Vec<AgentTaxRow>,
    /// 工号重复：(行号, 工号)。
    pub duplicate_numbers: Vec<(u32, String)>,
    /// 姓名和档案对不上：(行号, 文件里的姓名, 档案里的姓名)。
    pub name_mismatches: Vec<(u32, String, String)>,
    /// 工号不在名单里、或这个人本月不计发：(行号, 工号)。提醒并跳过，不算错误。
    pub unmatched: Vec<(u32, String)>,
    /// 税额不是数：(行号, 原文)。有这种行整批不写。
    pub bad_amounts: Vec<(u32, String)>,
    pub has_errors: bool,
}

// ---------- 导出 ----------

/// 导出工资表的结果（`export_payroll`）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PayrollExport {
    pub path: PathBuf,
    /// 在岗（年薪制）几人。
    pub on_duty: usize,
    /// 内退（待岗）几人。
    pub monthly: usize,
    /// 导出时带了敏感信息的完整值。
    pub reveal_sensitive: bool,
}

/// "另存为"对话框要的建议文件名，不含扩展名（`export_file_names`）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExportFileNames {
    /// 工资表的文件名，形如"公司简称工资表YYYYMM"。
    pub payroll: String,
    /// 工资条的文件名，形如"公司简称工资条YYYYMM"。
    pub pay_slips: String,
    /// 社保缴费明细的文件名，形如"公司简称社保缴费明细YYYYMM"（二期第 2 步开发方案 1.4.6）。
    pub social_detail: String,
}

// ---------- 参数版本 ----------

/// 一个参数这次计算用到的那一版（写 `pay_period.rule_versions_json` 用，封账时定稿）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RuleVersion {
    /// 生效月份，`YYYY-MM`。
    pub effective_from: String,
    /// 值的原文。
    pub value_text: String,
}

/// 键 → 这次计算用到的那一版。写成 JSON 的样子：
/// `{"pay.fixed_ratio":{"effective_from":"2026-01","value_text":"0.40"},"tax.basic_deduction":{"effective_from":"2026-01","value_text":"5000.00"}}`。
pub type RuleVersions = BTreeMap<String, RuleVersion>;

// ---------- 社保公积金（二期第 2 步 S3；结构照 SalaryStandardRow / AgentTaxRow 的样式） ----------

/// 参保信息、缴费基数清单的筛选条件（`enrollments`、`social_bases`）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SocialFilter {
    /// 只看这些部门（按档案上现在的部门算）；空 = 全部部门。
    pub departments: Vec<DepartmentId>,
    /// 只看这个险种；`None` = 全部险种。
    pub kind: Option<SocialKind>,
    /// 只看这个参保状态；`None` = 全部状态。缴费基数没有参保状态，这一栏对它不起作用。
    pub status: Option<EnrollStatus>,
    /// 把已作废的记录也列出来（作废的记录要能查到、能核对，红线 2：不物理删除）。
    pub include_voided: bool,
}

impl SocialFilter {
    /// 不筛选的默认条件：全部部门、全部险种、全部状态、不含作废的。
    pub fn new() -> Self {
        Self {
            departments: Vec::new(),
            kind: None,
            status: None,
            include_voided: false,
        }
    }
}

impl Default for SocialFilter {
    fn default() -> Self {
        Self::new()
    }
}

/// 参保信息清单的一行（`enrollments`）：一段参保信息和这个人的工号、姓名、部门。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SocialEnrollmentRow {
    pub enrollment: SocialEnrollment,
    pub employee_no: String,
    pub name: String,
    /// 档案上现在的部门名称；没有部门是空串。
    pub department: String,
}

/// 缴费基数清单的一行（`social_bases`）：一段基数、这个人的工号姓名部门和"上年度月平均应发"参考值。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SocialBaseRow {
    pub base: SocialBase,
    pub employee_no: String,
    pub name: String,
    /// 档案上现在的部门名称；没有部门是空串。
    pub department: String,
    /// 这个人"上年度月平均应发"的参考值（按当前年份的上一年算）。算不出也带说明文字，所以总有值。
    pub prev_year_avg: PrevYearAvg,
}

/// "上年度月平均应发"的参考值（`prev_year_avg_gross`、`SocialBaseRow.prev_year_avg`）。
///
/// 口径（二期第 2 步开发方案 0.3 假设 4）：上一年度各**已封账**工资月份此人应发工资合计 ÷ 他当年有数的月数。
/// 社保局的官方口径（比如 ÷12）请使用者与经办机构核对；这里只是参考值，采不采用由使用者定。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PrevYearAvg {
    /// 汇总的是哪一个年度。
    pub year: i16,
    /// 该年度各已封账工资月份的应发工资合计（单位"分"）；一个有数的月份都没有是 0。
    pub total_cents: i64,
    /// 有数的月数（当月应发工资有记录才算"有数"）。
    pub months: u32,
    /// 月平均（合计 ÷ 月数，四舍五入到分）；一个有数的月份都没有是 `None`。
    pub avg_cents: Option<i64>,
    /// 给使用者的说明；算得出的时候是空串。
    pub note: String,
}

/// 批量调整缴费基数的计划（`preview_base_batch`、`batch_adjust_bases`）。
///
/// "先看后写"：先拿 [`BaseBatchPlan`]（不含 `expected`）调 `preview_base_batch`，界面把预览逐人列给使用者看；
/// 使用者确认后把预览的 `rows` 原样放进 `expected` 再调 `batch_adjust_bases`。写入前逐行核对，
/// 预览和写入之间有人改过基数就拒。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BaseBatchPlan {
    /// 调整哪些人。界面把选中的部门展开成人员清单后交进来；服务层不再按部门展开。
    pub employees: Vec<EmployeeId>,
    /// 调整哪些险种（可多选）。
    pub kinds: Vec<SocialKind>,
    /// 每人每个选中险种的新基数（截断上下限**之前**的登记值，单位"分"，不能为负）。
    pub base_cents: i64,
    /// 新一段的起始缴费月份。
    pub start_month: YearMonth,
    /// 写进每一段的说明。
    pub note: String,
    /// 预览时逐人逐险种的现状快照（`BaseBatchPreview.rows` 原样带回）。写入时用它核对
    /// "预览和写入之间数据变了没有"；还没预览过就调写入会被拒。
    pub expected: Vec<BaseBatchRow>,
}

/// 预览时一段基数的快照（编号、起止、基数）：写入前拿它和库里现值比，对不上就是"数据变了"。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SocialBaseSnapshot {
    pub id: SocialBaseId,
    pub start_month: YearMonth,
    /// 截止月份（含）；`None` = 一直有效。
    pub end_month: Option<YearMonth>,
    pub base_cents: i64,
}

/// 批量调整预览（和写入核对）里的一行：一个人一个险种。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BaseBatchRow {
    pub employee: EmployeeId,
    pub employee_no: String,
    pub name: String,
    pub kind: SocialKind,
    /// 预览时这个人这个险种现行的一段（起始月不晚于新段起始月的最新一段）；没有现行段是 `None`。
    pub old: Option<SocialBaseSnapshot>,
    /// 旧段将被截止到的月份：旧段覆盖新段起始月时是新段起始月的上一个月（先截止、再接新段）；
    /// 旧段本来就截止在新段之前、或者没有旧段时是 `None`（旧段不动）。
    pub cut_to: Option<YearMonth>,
    /// 新一段的起始月份（计划里的值，逐行带上方便界面直接显示）。
    pub new_start: YearMonth,
    /// 新基数（单位"分"）。
    pub new_base_cents: i64,
    /// 这一行的问题（说清"哪一项、为什么、怎么改"）；有问题时整批不写。
    pub problem: Option<String>,
}

/// 批量调整的预览（`preview_base_batch`）。只读，不写库。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BaseBatchPreview {
    /// 逐人逐险种一行（按计划的人员、险种顺序）。
    pub rows: Vec<BaseBatchRow>,
    /// 有问题的行数；不为 0 时整批不写。
    pub error_rows: usize,
    /// 涉及的人数、险种数。
    pub employees: usize,
    pub kinds: usize,
}

/// 批量调整写入的结果（`batch_adjust_bases`）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BaseBatchReport {
    /// 写进去的新段数（人数 × 险种数；旧段的自动截止不算）。
    pub written: usize,
    /// 涉及的人数。
    pub employees: usize,
    /// 新一段的起始月份。
    pub start_month: YearMonth,
}

// ---------- 批量登记参保（先看后写；工作包 S6 的配套用例，做法照批量调整缴费基数） ----------

/// 批量登记参保的计划（`preview_enroll_batch`、`enroll_batch`）。
///
/// "先看后写"的用法同 [`BaseBatchPlan`]：先拿不含 `expected` 的计划调 [`preview_enroll_batch`]，
/// 界面把预览逐人逐险种列给使用者看；确认后把预览的 `rows` 原样放进 `expected` 再调
/// [`enroll_batch`]。写入前逐行核对，预览和写入之间参保信息变了就整批拒。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EnrollBatchPlan {
    /// 给哪些人登记。界面把选中的部门展开成人员清单后交进来；服务层不再按部门展开。
    pub employees: Vec<EmployeeId>,
    /// 登记哪些险种（可多选）。
    pub kinds: Vec<SocialKind>,
    /// 登记成什么参保状态（本单位缴 / 其他单位缴 / 不缴）。
    pub status: EnrollStatus,
    /// 新一段的起始缴费月份。
    pub start_month: YearMonth,
    /// 写进每一段的说明。
    pub note: String,
    /// 预览时逐人逐险种的现状快照（`EnrollBatchPreview.rows` 原样带回）。写入时用它核对
    /// "预览和写入之间数据变了没有"；还没预览过就调写入会被拒。
    pub expected: Vec<EnrollBatchRow>,
}

/// 预览里一段参保信息的现状快照（编号、起止、状态）：写入前拿它和库里现值比，对不上就是"数据变了"。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EnrollSegmentSnapshot {
    pub id: SocialEnrollmentId,
    pub start_month: YearMonth,
    /// 截止月份（含）；`None` = 一直有效。
    pub end_month: Option<YearMonth>,
    pub status: EnrollStatus,
}

/// 这一行的处置：新增一段、还是跳过（这个人这个险种已经登记过）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EnrollBatchAction {
    /// 新增一段自起始月起、不设截止的参保信息。
    Add,
    /// 跳过：已有一段覆盖起始月、或起始月之后才开始的段，不动库里的记录。
    Skip,
}

/// 批量登记预览（和写入核对）里的一行：一个人一个险种。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EnrollBatchRow {
    pub employee: EmployeeId,
    pub employee_no: String,
    pub name: String,
    pub kind: SocialKind,
    /// 新增还是跳过。
    pub action: EnrollBatchAction,
    /// 跳过的原因（`action = Skip` 时有值）："已登记：YYYY-MM 起 ××"。
    pub skip_reason: Option<String>,
    /// 预览时这个人这个险种最新的一段（没有段是 `None`）。写入前照它核对"数据变了没有"。
    pub existing: Option<EnrollSegmentSnapshot>,
    /// 要新增的那一段的起始月份（计划里的值，逐行带上方便界面直接显示）。
    pub new_start: YearMonth,
}

/// 批量登记的预览（`preview_enroll_batch`）。只读，不写库。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EnrollBatchPreview {
    /// 逐人逐险种一行（按计划的人员、险种顺序）。
    pub rows: Vec<EnrollBatchRow>,
    /// 会新增的段数（跳过的行不算）。
    pub added: usize,
    /// 会跳过的段数（已登记的）。
    pub skipped: usize,
    /// 涉及的人数。
    pub employees: usize,
}

/// 批量登记写入的结果（`enroll_batch`）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EnrollBatchReport {
    /// 新增的段数。
    pub added: usize,
    /// 跳过的段数（已登记的）。
    pub skipped: usize,
    /// 涉及的人数（新增的加上跳过的）。
    pub employees: usize,
    /// 新一段的起始月份。
    pub start_month: YearMonth,
}

/// 欠款台账里一笔流水的方向（`ArrearsEntryRow.flow`）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ArrearsFlow {
    /// 欠款产生（当月社保个人部分工资不够扣，或手工登记的欠款）。
    Produced,
    /// 收回（从工资里自动补扣、或本人交现金等手工收回）。
    Recovered,
}

/// 欠款构成里的一笔流水（`ArrearsRow.entries`）。金额是**带符号**的：产生的欠款是正数、
/// 手工收回的台账行是负数、从工资补扣的收回按正数列——方向以 [`ArrearsFlow`] 为准，界面照它显示。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ArrearsEntryRow {
    /// 这笔流水挂在哪个工资月份（欠款产生 / 收回登记 / 补扣落到的月份）。
    pub month: PayMonth,
    pub flow: ArrearsFlow,
    /// 记账方式名称（"计算自动记" / "手工登记" / 手工收回行的"手工收回"）。
    pub source_label: String,
    /// 带符号金额，单位"分"：正数是欠款产生，负数是手工收回（不从工资扣的收回在台账里的记法）。
    pub amount_cents: i64,
    /// 原因。
    pub reason: String,
    /// 这笔流水是欠款台账里的哪一行（`social_arrears`，含手工收回的负数行）。
    /// 从工资补扣的收回是 `pay_adjustment` 的记录，不是台账行，为 `None`——它要作废得走
    /// "一次性发放与补差"页面的补差作废，不属于欠款块的操作。
    pub record: Option<SocialArrearsId>,
}

/// 欠款余额块的一行（`arrears_list`）：一个有余额（或有一笔欠款流水）的人。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ArrearsRow {
    pub employee: EmployeeId,
    pub employee_no: String,
    pub name: String,
    /// 档案上现在的部门名称；没有部门是空串。
    pub department: String,
    /// 未还余额（单位"分"）：Σ 未作废欠款行的带符号金额（手工收回的负数行抵减）− Σ 未作废的补扣欠款。
    pub balance_cents: i64,
    /// 最早一笔还没收回的欠款所在的工资月份（按未作废的**正数**流水里最早的一个月算，
    /// 不做逐笔核销的先进先出匹配）；没有欠款流水是 `None`。
    pub earliest_month: Option<PayMonth>,
    /// 构成：每一笔产生和每一笔收回，按月份先后。
    pub entries: Vec<ArrearsEntryRow>,
}

/// 自动计算的启用状态（`social_auto_status`）：五个预置项目是不是已经带公式，启用操作的记录。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SocialAutoStatus {
    /// 五个预置项目全部是"按公式算"、公式槽都对得上 = 已启用。
    pub enabled: bool,
    /// 启用操作的时间（操作日志里那一条）；没启用、或日志里找不到是 `None`。
    pub enabled_at: Option<String>,
    /// 启用的操作人；同上。
    pub enabled_by: Option<String>,
}

/// 启用自动计算的结果（`enable_social_auto`）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SocialAutoReport {
    /// 编辑中月份里转成覆盖值的手工格数（显示的数不变，来源改成"改过的"）。
    pub overridden_cells: usize,
    /// 重算的编辑中月份数。
    pub recalculated_months: usize,
    /// 因此进了"算不出来"的人数（各编辑中月份去重后的人数；启用之后参保、基数、参数没录齐的人都会进）。
    pub problem_employees: usize,
}

/// 导出社保缴费明细的结果（`export_social_detail`，二期第 2 步开发方案 1.4.6）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SocialDetailExport {
    /// 写出的文件路径（没带扩展名时补了 `.xlsx`）。
    pub path: PathBuf,
    /// 明细里的人数（有出行的人：本月有"本单位缴 / 其他单位缴"参保记录的人）。
    pub employees: usize,
    /// 明细的行数（每人每险种一行）。
    pub rows: usize,
    /// 导出时带了敏感信息的完整值（身份证号没打掩码）。
    pub reveal_sensitive: bool,
}
