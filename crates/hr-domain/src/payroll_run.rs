//! 整月计算：把一个人的各项按先后顺序串成一行工资，再给名单里的每个人各算一行（二期开发方案 3.3；领域分册 2.10、2.12、2.13）。
//!
//! [`calculate`] 不碰数据库、不读时钟、不读环境变量：算一个月要用的全部输入（工资项目和属性、参数版本、每个人的薪酬标准、
//! 手工项、调整记录、个税的累计数）都在 [`PeriodInput`] 里，由服务层装配；封账快照存的也是它（[`crate::snapshot`]），
//! 复算就是把快照里的输入原样再交给同一个 [`calculate`]。容器只用 `BTreeMap` 和切片，不依赖迭代的顺序，
//! 所以同一段输入永远得到同一个结果。
//!
//! 每个人按固定的 12 步算（第 4.5 步社保个人部分是二期第 2 步加的，五个社保槽没有项目时这一步什么都不做），
//! 后面的步骤只用得到前面的结果。金额一律是整数"分"，各项公式里的取整只在 [`crate::payroll`]、[`crate::tax`]、
//! [`crate::social`] 里各做一次，这里只相加减、不取整：不计发的人跳过 → 薪酬标准 → 不足月折算和发薪项 → 手工项
//! （先看符号、再取整）→ 社保个人部分（K/M/O/大病/P 五个可选槽）→ 应发工资 J → 社保公积金合计 Q → 个税 R
//! （被"改为手工数"改过的槽和 R 采用改过的数）→ 扣款合计 S、税后工资 T → 工会经费 U → 实发工资 V。
//! 实发为负不是错：金额照算、[`PayLineResult::net_cents`] 是负数，提醒由服务层拿 [`NEGATIVE_NET_HINT`] 生成。
//!
//! 两类问题分开。**整月的**问题是数据本身坏了（工资项目编码重复、公式槽不唯一、同一个人出现两次、缺参数），
//! [`calculate`] 返回 `Err`；**一个人的**问题（没有薪酬标准、手工项是负数、调整记录自相矛盾、个税算不出来……）只把他自己
//! 放进 [`PeriodOutput::problems`]，他的那一行金额为空，别人照算。
//!
//! [`tax_amounts`] 是"一笔工资进个税的三项"唯一的定义：[`calculate`] 第 7 步用它，服务层从已封账月份的快照里取回一笔的数
//! 也用它。计税只看工资项目的"计入应发"和"计税属性"两个属性，不看数值是公式、薪酬标准还是手工录入来的。

use std::collections::{BTreeMap, BTreeSet};

use jiff::civil::Date;
use serde::{Deserialize, Serialize};

use crate::dates::YearMonth;
use crate::error::DomainError;
use crate::model::{EmployeeId, ItemStatus};
use crate::pay_model::codes::pay_item;
use crate::pay_model::{
    AdjustmentKind, EnrollStatus, NoTaxCategory, PayFormula, PayItem, PayItemKind, PayMemberId,
    PayMethod, PayMonth, PayRule, PaySource, SocialKind, TaxAttribute, TaxMethod, TaxPeriod,
};
use crate::pay_rule::{self, PayRuleSet, UnionBase};
use crate::payroll;
use crate::social;
use crate::tax::{self, TaxHistory, TaxPeriodAmounts};

// 出错时 `DomainError.field` 的取值（领域分册 1.4）：服务层和界面按它把提示放到对应的位置。
const FIELD_STANDARD: &str = "standard";
const FIELD_TAX: &str = "tax";
const FIELD_ADJUSTMENT: &str = "adjustment";
const FIELD_ITEMS: &str = "items";
const FIELD_MEMBERS: &str = "members";
// 使用者后来加的工资项目，编码是运行时的字符串，而 `DomainError.field` 只能是 `&'static str`：这类项目上的问题统一记在
// 它名下，是哪一项由文字里的名称说清（见 `item_field`）。预置项目的编码是常量，原样给出。
const FIELD_CUSTOM_ITEM: &str = "custom_item";
// 整数"分"相加减溢出时的说明（领域分册 1.4：走 `DomainError::general`，不针对某个字段）。
const OUT_OF_RANGE: &str = "金额超出系统能计算的范围";

/// 实发工资为负时给使用者的提醒（领域分册 2.13）。`calculate` 不出提醒，`PeriodOutput` 也没有提醒的栏目：
/// 服务层按 `net_cents < 0` 的行拿这句话生成页面的提醒。
///
/// 二期第 2 步补上欠款的出路（开发方案 1.4.4）：社保个人部分造成的负实发不用处理——服务层已自动记为欠款
/// （单位垫付中），之后月份自动补扣；其他原因照旧二选一。社保那一行由服务层换成 [`crate::pay::view`]
/// 侧的"已记欠款"提醒（`WarningKind::ArrearsCharged`），这里的话给的是其余的行。
pub const NEGATIVE_NET_HINT: &str = "实发工资为负（扣款超过了应发）。社保个人部分造成的负实发不用处理：系统已自动记为\
     欠款（单位垫付中），之后月份的工资会自动补扣。其他原因的负实发处理办法二选一：把负数记成一笔「欠扣」，下个月做一笔\
     不计税的补扣；或者在这一行填上手工处理的说明。不处理的行不能封账。";

// ---------- 输入 ----------

/// 算一个工资月份需要的全部输入（不碰数据库；封账快照存的就是它）。所有字段都能序列化：字段名就是 Rust 的字段名，
/// 金额是整数"分"，日期写成 `YYYY-MM-DD`、年月写成 `YYYY-MM`（二期开发方案 2.6、领域分册 3.2）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PeriodInput {
    /// 工资月份（劳动对应的月份）：工资规则按它取值，不足月折算也按它算。
    pub month: PayMonth,
    /// 税款所属期：个税参数按它取值，累计数按它归期。次月发放时它比工资月份晚一期。
    pub tax_period: TaxPeriod,
    /// 当时的工资项目和各自的属性，含停用的；计算只用启用的。
    pub items: Vec<PayItem>,
    /// 这次计算用到的每一个参数的版本（原文）；[`calculate`] 开头由 [`pay_rule::resolve`] 按各自的归期取齐并校验。
    pub rules: Vec<PayRule>,
    /// 名单里的每个人；输出的行和它一一对应、顺序相同。
    pub employees: Vec<EmployeePayInput>,
}

/// 名单里的一个人算工资要用的输入。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EmployeePayInput {
    /// 员工编号；输出里按它找到这个人的那一行和他的问题。
    pub employee_id: EmployeeId,
    /// 冻结显示用的文字（工号）；整月的错误和个人的问题里也用它指人。
    pub employee_no: String,
    /// 姓名（冻结的文字）。
    pub name: String,
    /// 取名单时算出的"这个月月末所在的部门"的名称。
    pub department_name: String,
    /// 名单上的编号；编辑中的月份有，复算时从快照读。
    pub member_id: Option<PayMemberId>,
    /// 名单口径（按哪一种发法），决定用年薪制还是固定月金额的公式。和现行薪酬标准的发法对不上由服务层装配时拦住。
    pub pay_method: PayMethod,
    /// 本月是否计发。不计发的人这一行金额为空、不进合计，他的个税上下文由服务层装配成零。
    pub included: bool,
    /// 取的是哪一段薪酬标准：编号、生效月份、金额。没有现行有效的一段时是 `None`，这个人记一条问题。
    pub standard: Option<StandardRef>,
    /// 这个月里在职的起止日（含）；整月在职是 `None`。有值时发薪项按不足整月折算。
    /// 带了 `with` 的字段缺失时 serde 不会按 `Option` 的特例读成空，所以要写明 `default`（缺的就是整月在职）。
    #[serde(default, with = "crate::pay_model::day_range")]
    pub employed: Option<(Date, Date)>,
    /// 手工项：项目编码 → 录入的数（取整之前，单位"分"；没填为 `None`）。出现不是手工项的编码一律忽略——
    /// 被按扣缴端的数改过的 R 走 [`Self::overrides`]，不走这里。
    pub manual: Vec<(String, Option<i64>)>,
    /// 文字项：项目编码 → 内容。
    pub texts: Vec<(String, String)>,
    /// 本月落到这个人名下的一次性发放、补发补扣和税款差额。
    pub adjustments: Vec<AdjustmentInput>,
    /// 被手工改过的计算项：项目编码 → 生效的数。第 1 步只有 R（`income_tax`）；二期第 2 步起五个社保槽
    /// 的编码（"改为手工数"的覆盖值）也认。别的编码出现也忽略。它是后来加的字段，早于它的快照里没有，
    /// 读到空的。
    #[serde(default)]
    pub overrides: Vec<(String, i64)>,
    /// 这个缴费月份的参保与基数（服务层按缴费月份取好；一险种至多一条）。二期第 2 步加的字段，
    /// 早于它的快照里没有，读到空的（旧快照走手工项路径，这里根本用不到）。
    #[serde(default)]
    pub social: Vec<SocialContribution>,
    /// 个税这一步要用的累计数和同一期的前几笔。
    pub tax: EmployeeTaxContext,
}

/// 这个人在某个缴费月份的一个险种上的参保状态和基数（装配进 [`EmployeePayInput::social`]；
/// 二期第 2 步开发方案 1.2）。编码写的是存库文字（[`SocialKind`]、[`EnrollStatus`] 的 `as_str`），
/// 和快照里别的枚举写法一致。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SocialContribution {
    /// 险种编码（[`SocialKind`] 的存库文字）。
    pub kind: String,
    /// 参保状态（[`EnrollStatus`] 的存库文字）。
    pub status: String,
    /// 该险种本缴费月份的基数（截断前的登记值）；没有登记为 `None`。
    pub base_cents: Option<i64>,
}

/// 取的是哪一段薪酬标准。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StandardRef {
    /// 那一段的编号。
    pub id: i64,
    /// 那一段的生效月份。
    #[serde(with = "crate::pay_model::year_month")]
    pub effective_from: YearMonth,
    /// 那一段的金额，单位"分"：年薪制是年度薪酬，固定月金额是每月金额。
    pub amount_cents: i64,
}

/// 本月落到某个人名下的一笔一次性发放、补发、补扣或税款差额（计算要用的那几栏）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AdjustmentInput {
    /// 记录的编号。
    pub id: i64,
    pub kind: AdjustmentKind,
    /// 带符号，单位"分"：正数是发，负数是扣。
    pub amount_cents: i64,
    /// 计税方式；税款差额固定是"不计税"。
    pub tax_method: TaxMethod,
    /// 不计税时的名目；别的计税方式下是 `None`。
    pub category: Option<NoTaxCategory>,
    /// 是否计入应发工资 J。勾了的补发只进一次应发、也只计一次税。
    pub in_gross: bool,
    /// 是否计入工会经费的基数。
    pub in_union_base: bool,
}

/// 个税这一步要用的上下文：本纳税年度本期之前的累计数、同一税款所属期里别的工资月份已经计提的数、本笔认领的扣除额。
/// 全部由服务层装配（领域分册 3.1），这里只说明装配好之后各是什么。不计发的人服务层把它整个装配成零
/// （`history` 全零、`sibling` 为空、`already_withheld_cents` 和 `extra_deduction_cents` 是 0、`claims_month` 为 true），
/// 快照里才不会留下"好像认领过扣除"的数。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EmployeeTaxContext {
    /// 期初累计数 + 本期之前各已封账税款所属期的合计；`months_employed` 含同期前几笔已经认领的月份。
    pub history: TaxHistory,
    /// 同一税款所属期里别的工资月份（已计提）的三项合计；没有别的月份是 `None`。前几笔里这个人不计发的也记 `Some`（三项是 0），
    /// 免得 [`calculate`] 把"没有认领本期"误报成问题。
    pub sibling: Option<TaxPeriodAmounts>,
    /// 同一期里前面各笔生效的 R 之和：按扣缴端的数改过的按改过的数，扣掉了税款差额。
    pub already_withheld_cents: i64,
    /// 本笔是否认领"这一期的减除费用和任职月份"：同一期的第一笔为 true，后面的为 false。
    pub claims_month: bool,
    /// 本笔认领的专项附加扣除和其他扣除的月合计。同一期只认领一次：认领本期月份时就是本期的应扣月合计；
    /// 不认领时是"应扣月合计 − 同期前几笔里计发的那些笔已经认领的数之和"。
    pub extra_deduction_cents: i64,
    /// 封账前录入的扣缴端税额。只记在快照里，计算不用它——采用要经"按扣缴端的数改 R"那一个动作，改过的数走 `overrides`。
    pub agent_tax_cents: Option<i64>,
}

// ---------- 输出 ----------

/// 一个人算完的一行。封账时整个存进 `pay_snapshot.result_json`，所以能序列化。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PayLineResult {
    /// 这一行是谁的。
    pub employee_id: EmployeeId,
    /// 照输入：这个人本月计不计发。
    pub included: bool,
    /// 项目编码 → 金额（单位"分"）。没填的手工项、这个人没有的项目不在里面；不计发的人、算不出来的人是空的。
    pub amounts: BTreeMap<String, i64>,
    /// 文字项（备注）：项目编码 → 内容。
    pub texts: BTreeMap<String, String>,
    /// 被手工改过的计算项的编码；第 1 步只会有 `income_tax`，二期第 2 步起还有五个社保槽的编码。
    pub overrides: Vec<String>,
    /// 实发工资；不计发的人、算不出来的人是 `None`。可以是负数（扣款超过了应发），那不是错。
    pub net_cents: Option<i64>,
}

impl PayLineResult {
    /// 不计发的人的那一行：金额为空，文字原样带回。
    fn not_included(employee: &EmployeePayInput) -> Self {
        Self {
            employee_id: employee.employee_id,
            included: false,
            amounts: BTreeMap::new(),
            texts: employee.texts.iter().cloned().collect(),
            overrides: Vec::new(),
            net_cents: None,
        }
    }

    /// 算不出来的人的那一行：`included` 照输入，金额、改过的计算项、文字都为空（分册只约定了前两项，
    /// 文字一并清空，免得一行里只剩下没算过的内容）。
    fn broken(employee: &EmployeePayInput) -> Self {
        Self {
            employee_id: employee.employee_id,
            included: employee.included,
            amounts: BTreeMap::new(),
            texts: BTreeMap::new(),
            overrides: Vec::new(),
            net_cents: None,
        }
    }
}

/// 一个人算不出来的原因。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PayProblem {
    /// 算不出来的那个人。
    pub employee_id: EmployeeId,
    /// 说清"哪一项、为什么、怎么改"的提示，可以直接给使用者看。
    pub error: DomainError,
}

/// 整月计算的结果。没有提醒的栏目：实发为负之类的提醒由服务层按这里的行生成。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PeriodOutput {
    /// 和输入的 `employees` 一一对应、顺序相同。
    pub lines: Vec<PayLineResult>,
    /// 算不出来的人（这些行的金额为空，不影响别人）；按输入的顺序。
    pub problems: Vec<PayProblem>,
    /// 合计行：只加"计发、而且算完了"的行。
    pub totals: BTreeMap<String, i64>,
}

// ---------- 整月计算 ----------

/// 整月计算。同一段输入永远得到同一个结果。
///
/// 先做整月的检查，任何一条不过就返回 `Err`（数据本身坏了，谁都算不了）：
/// - `items` 里编码重复、十个必需公式槽（[`PayFormula::REQUIRED`]）不是各恰好有一个**启用**的项目 → `field` 是 `items`；
/// - `employees` 里同一个人出现两次 → `field` 是 `members`；
/// - [`pay_rule::resolve`] 缺参数或参数值不对 → 那个错误原样往上抛（`field` 是参数的键）。
///
/// 然后对每个人按 12 步各算一行（领域分册 2.10，第 4.5 步社保个人部分是二期第 2 步加的）：不计发的人金额为空、跳过；
/// 其余的人算不出来只把他自己放进 [`PeriodOutput::problems`]（那一行 `included` 照输入、金额为空、`net_cents` 为空），
/// 别人照算。合计只加计发、而且算完了的行。这里不读时钟、不查库、不读环境变量。
pub fn calculate(input: &PeriodInput) -> Result<PeriodOutput, DomainError> {
    let items = ItemTable::build(&input.items)?;
    check_members(&input.employees)?;
    let rules = pay_rule::resolve(&input.rules, input.month, input.tax_period)?;

    let mut lines = Vec::with_capacity(input.employees.len());
    let mut problems = Vec::new();
    for employee in &input.employees {
        match compute_line(employee, &input.items, &items, &rules, input.tax_period) {
            Ok(line) => lines.push(line),
            Err(error) => {
                lines.push(PayLineResult::broken(employee));
                problems.push(PayProblem {
                    employee_id: employee.employee_id,
                    error,
                });
            }
        }
    }
    let totals = sum_totals(&lines)?;
    Ok(PeriodOutput {
        lines,
        problems,
        totals,
    })
}

/// 整月的检查之三：名单里同一个人出现两次（库里 `pay_member` 有唯一约束，这里防的是坏快照和坏数据）。
fn check_members(employees: &[EmployeePayInput]) -> Result<(), DomainError> {
    let mut seen = BTreeSet::new();
    for employee in employees {
        if !seen.insert(employee.employee_id) {
            return Err(DomainError::new(
                FIELD_MEMBERS,
                format!(
                    "名单里同一个人（工号 {}）出现了两次，请重新取名单",
                    employee.employee_no
                ),
            ));
        }
    }
    Ok(())
}

/// 合计行：每个项目编码，把计发、而且算完了的行的金额加起来。出错的行和不计发的人金额是空的，自然不进合计；
/// 这里仍按"计发、算完了"再筛一遍，不依赖那一层约定。溢出是整月的问题，返回 `Err`。
fn sum_totals(lines: &[PayLineResult]) -> Result<BTreeMap<String, i64>, DomainError> {
    let mut totals: BTreeMap<String, i64> = BTreeMap::new();
    for line in lines {
        if !line.included || line.net_cents.is_none() {
            continue;
        }
        for (code, cents) in &line.amounts {
            let total = totals.entry(code.clone()).or_default();
            *total = add_cents(*total, *cents)?;
        }
    }
    Ok(totals)
}

/// 整月检查通过之后的工资项目表：把 [`calculate`] 里反复要用的几份查找一次备好。
struct ItemTable<'a> {
    /// 启用的项目里参与属性合计的那一些（哪些算，见 [`is_input_item`]），按输入的顺序。
    inputs: Vec<&'a PayItem>,
    /// 每个公式槽那个启用的项目（按出现的先后）；整月检查保证了十个槽都有、各只有一个。只有十个，查找按线性扫描，
    /// 不必要求 `PayFormula` 能排序。
    slots: Vec<&'a PayItem>,
    /// 启用的文字项的编码。
    text_codes: BTreeSet<&'a str>,
    /// "年度薪酬"这一项是不是启用的。
    annual_salary_active: bool,
}

impl<'a> ItemTable<'a> {
    /// 整月的检查之一、之二：编码不重复；十个公式槽各恰好有一个**启用**的项目。
    fn build(items: &'a [PayItem]) -> Result<Self, DomainError> {
        let mut seen: BTreeMap<&str, &PayItem> = BTreeMap::new();
        let mut table = Self {
            inputs: Vec::new(),
            slots: Vec::new(),
            text_codes: BTreeSet::new(),
            annual_salary_active: false,
        };
        for item in items {
            // 编码唯一不分启停（库里的约束也是全表唯一）；下面的都只看启用的项目
            if let Some(first) = seen.insert(item.code.as_str(), item) {
                return Err(DomainError::new(
                    FIELD_ITEMS,
                    format!(
                        "工资项目里有两个项目的编码都是「{}」（「{}」和「{}」），请重启程序或到「工资项目」里检查",
                        item.code, first.name, item.name
                    ),
                ));
            }
            if item.status != ItemStatus::Active {
                continue;
            }
            if is_input_item(item) {
                table.inputs.push(item);
            }
            if item.kind == PayItemKind::Text {
                table.text_codes.insert(item.code.as_str());
            }
            if item.code == pay_item::ANNUAL_SALARY {
                table.annual_salary_active = true;
            }
            // 同一个公式有两个启用的项目，J、R 就有两种算法
            if let Some(formula) = item.formula {
                if let Some(first) = table.find_slot(formula) {
                    return Err(DomainError::new(
                        FIELD_ITEMS,
                        format!(
                            "工资项目里有两个启用项目的公式都是「{}」（「{}」和「{}」），同一项工资会有两种算法；\
                             请停用其中一个，或重启程序让预置项目恢复唯一",
                            slot_name(formula),
                            first.name,
                            item.name
                        ),
                    ));
                }
                table.slots.push(item);
            }
        }
        // 预置项目随启动补齐、带公式的不能停用，缺了是程序或数据出了问题。
        // 只要求十个必需槽：五个社保槽是可选的，项目还是手工项时（没启用自动计算的库，包括
        // 第 1 步封账月份的旧快照）槽是空的，完整性检查若扩成 15 项旧快照直接复算不了
        for formula in PayFormula::REQUIRED {
            if table.find_slot(formula).is_none() {
                return Err(DomainError::new(
                    FIELD_ITEMS,
                    format!(
                        "工资项目里缺少公式为「{}」的那一项（预置项目不能停用），请重启程序或到「工资项目」里检查",
                        slot_name(formula)
                    ),
                ));
            }
        }
        Ok(table)
    }

    /// 公式槽 `formula` 那个启用的项目；没有（整月检查之前）是 `None`。
    fn find_slot(&self, formula: PayFormula) -> Option<&'a PayItem> {
        self.slots
            .iter()
            .copied()
            .find(|item| item.formula == Some(formula))
    }

    /// 公式槽 `formula` 那个启用的项目。整月检查之后一定有；返回 `Result` 只是不留给调用方一个可能的 panic。
    fn slot(&self, formula: PayFormula) -> Result<&'a PayItem, DomainError> {
        self.find_slot(formula).ok_or_else(|| {
            DomainError::general(format!(
                "程序的问题：工资项目里找不到公式为「{}」的启用项目",
                slot_name(formula)
            ))
        })
    }
}

/// 这个项目的数值是不是"输进来的"——和"算出来的"相对。输进来的参与应发、社保合计、计税、工会经费基数、实发的属性合计；
/// 算出来的（应发工资、社保合计、个税、扣款合计、税后工资、工会经费、实发工资七个槽）是这些合计的结果，不能再进合计。
///
/// 输进来的包括：手工项、年度薪酬这类不带公式的项目，和三个公式发放项（固定工资、预发绩效、固定发放额）。后三个虽然是
/// 按公式算的，它们的数在第一步就定了、又是别人计算的输入，所以和手工发放项一视同仁："计入应发"关掉之后照样进实发、
/// 按计税属性进计税收入（二期开发方案 3.3 第 7 步，第 3 轮修订）。
fn is_input_item(item: &PayItem) -> bool {
    match item.formula {
        None => true,
        Some(formula) => {
            item.kind == PayItemKind::Earning
                && matches!(
                    formula,
                    PayFormula::FixedFromAnnual
                        | PayFormula::AdvanceFromAnnual
                        | PayFormula::StandardAmount
                )
        }
    }
}

/// 公式槽的简称，用在"缺少公式为「…」的那一项"这类说明里。`PayFormula::label` 带着公式本身，放进这句话太长。
fn slot_name(formula: PayFormula) -> &'static str {
    match formula {
        PayFormula::FixedFromAnnual => "固定工资",
        PayFormula::AdvanceFromAnnual => "预发绩效",
        PayFormula::StandardAmount => "固定发放额",
        PayFormula::Gross => "应发工资",
        PayFormula::SocialPension => "代扣养老",
        PayFormula::SocialUnemployment => "代扣失业",
        PayFormula::SocialMedical => "代扣医疗基本险",
        PayFormula::SocialCriticalIllness => "大病医疗",
        PayFormula::SocialHpf => "代缴公积金",
        PayFormula::SocialTotal => "代扣代缴社保公积金合计",
        PayFormula::IncomeTax => "代扣个人所得税",
        PayFormula::DeductionTotal => "扣款合计",
        PayFormula::AfterTax => "税后工资",
        PayFormula::UnionFee => "代扣工会经费",
        PayFormula::NetPay => "实发工资",
    }
}

/// 工资项目的编码做成 `DomainError.field`：预置项目的编码是常量，原样给出；使用者后来加的项目编码是运行时的字符串，
/// 而 `field` 只能是 `&'static str`，退回到 `custom_item`（名称已经在文字里说清是哪一项）。
fn item_field(code: &str) -> &'static str {
    pay_item::PRESET
        .iter()
        .copied()
        .find(|preset| *preset == code)
        .unwrap_or(FIELD_CUSTOM_ITEM)
}

/// 算一个人的一行（领域分册 2.10 的 12 步，第 4.5 步是二期第 2 步加的）。任何一步不过都返回这个人的问题，
/// 由 [`calculate`] 记进 `problems`。
/// `all_items` 是输入里的全部项目（含停用的，[`tax_amounts`] 自己筛启用的）；`items` 是整月检查之后备好的查找表。
fn compute_line(
    employee: &EmployeePayInput,
    all_items: &[PayItem],
    items: &ItemTable<'_>,
    rules: &PayRuleSet,
    tax_period: TaxPeriod,
) -> Result<PayLineResult, DomainError> {
    // 第 1 步：不计发的人金额为空，跳过。他的个税上下文由服务层装配成零，后面的防呆轮不到他
    if !employee.included {
        return Ok(PayLineResult::not_included(employee));
    }
    let tax_input = &employee.tax;
    let mut amounts: BTreeMap<String, i64> = BTreeMap::new();

    // 第 2 步：薪酬标准。现行的一段由服务层选好放在输入里
    let Some(standard) = employee.standard.as_ref() else {
        return Err(DomainError::new(
            FIELD_STANDARD,
            "没有现行有效的薪酬标准，请到「薪酬标准」里给这个人登记",
        ));
    };
    let standard_amount = standard.amount_cents;

    // 第 3 步：不足整月的折算系数和发薪项。整月在职（或整月就是 1 日起、月末止）时 days 是 None
    let days = match employee.employed {
        Some((from, to)) => payroll::proration(from, to, &rules.proration, &rules.holidays)?,
        None => None,
    };
    let days = days.as_ref();
    match employee.pay_method {
        PayMethod::Annual => {
            // E 列：年度薪酬，不足月的月份也显示整年的数
            if items.annual_salary_active {
                amounts.insert(pay_item::ANNUAL_SALARY.to_string(), standard_amount);
            }
            let fixed_item = items.slot(PayFormula::FixedFromAnnual)?;
            let fixed_wage = payroll::apply_ratio(standard_amount, rules.fixed_ratio, days)?;
            amounts.insert(fixed_item.code.clone(), fixed_wage);
            // 预发绩效的比例是"绩效比例 × 预发比例"：两个比例先在 Decimal 里精确相乘，只传一个数进去，不分两步乘
            let ratio = rules
                .performance_ratio
                .checked_mul(rules.advance_ratio)
                .ok_or_else(|| DomainError::general(OUT_OF_RANGE))?;
            let advance_item = items.slot(PayFormula::AdvanceFromAnnual)?;
            let advance_performance = payroll::apply_ratio(standard_amount, ratio, days)?;
            amounts.insert(advance_item.code.clone(), advance_performance);
        }
        PayMethod::Monthly => {
            // 固定月金额只有固定发放额这一项，没有年度薪酬、固定工资和预发绩效
            let amount_item = items.slot(PayFormula::StandardAmount)?;
            let fixed_amount = payroll::monthly_amount(standard_amount, days)?;
            amounts.insert(amount_item.code.clone(), fixed_amount);
        }
    }

    // 第 4 步：手工项。按项目的取整方式取整一次，之后都用取整后的数。遍历项目而不是遍历 manual：
    // manual 里不是手工项的编码、停用的项目，自然被忽略。同一个编码录了两次以后一次为准（库里不该有）
    let manual: BTreeMap<&str, Option<i64>> = employee
        .manual
        .iter()
        .map(|(code, value)| (code.as_str(), *value))
        .collect();
    for item in &items.inputs {
        if item.source != PaySource::Manual
            || !matches!(item.kind, PayItemKind::Earning | PayItemKind::Deduction)
        {
            continue;
        }
        // 没填的手工项这一格留空：amounts 里不放它，合计里按 0
        let Some(&Some(cents)) = manual.get(item.code.as_str()) else {
            continue;
        };
        // 先看符号：发放项、扣款项都不能是负数（扣款项填正数，系统从应发里减）
        if cents < 0 {
            return Err(match item.kind {
                PayItemKind::Earning => DomainError::new(
                    item_field(&item.code),
                    format!("「{}」是发放项，请填 0 或正数；要扣钱请用扣款项", item.name),
                ),
                _ => DomainError::new(
                    item_field(&item.code),
                    format!("「{}」是扣款项，请填正数（系统会从应发里减去）", item.name),
                ),
            });
        }
        amounts.insert(item.code.clone(), payroll::round_item(cents, item.rounding));
    }

    // 第 4.5 步（二期第 2 步新增）：社保个人部分。五个社保槽是可选的：项目还是手工项时（没启用自动计算的库）
    // 槽是空的，这一步什么都不做；启用之后逐槽按参保状态、基数和比例算。被"改为手工数"覆盖的槽在这里
    // 就换成覆盖值——社保合计 Q（第 6 步）和个税 R（第 7 步）都按覆盖值往下算。改过的槽记进 overrides，
    // 与第 7.7 步 R 的机制同一套。
    let mut overrides = Vec::new();
    let social_slots: Vec<&PayItem> = PayFormula::SOCIAL_SLOTS
        .iter()
        .filter_map(|formula| items.find_slot(*formula))
        .collect();
    if !social_slots.is_empty() {
        let Some(social_params) = rules.social.as_ref() else {
            // 社保参数一个版本都没有：这个人算不出来（缺参数可以之后补、补完重算，不炸整月）
            return Err(DomainError::new(
                item_field(&social_slots[0].code),
                "还没有设置各险种的缴费比例和基数上下限，请到缴费参数里填入并核对，然后重新计算",
            ));
        };
        for slot in social_slots.iter().copied() {
            let Some(formula) = slot.formula else {
                continue;
            };
            match social_slot_cents(formula, slot, employee, social_params)? {
                // other_unit / none 的槽不出数：amounts 里不放它，合计里按 0
                None => {}
                Some(cents) => {
                    let effective = match employee
                        .overrides
                        .iter()
                        .rev()
                        .find(|(code, _)| code == &slot.code)
                    {
                        Some(&(_, replaced)) => {
                            overrides.push(slot.code.clone());
                            replaced
                        }
                        None => cents,
                    };
                    amounts.insert(slot.code.clone(), effective);
                }
            }
        }
    }

    // 第 5 步：应发工资 J = 计入应发的发放项 − 计入应发的扣款项 + 勾了"计入应发"的调整记录（带符号）。
    // 三个公式发放项按它们自己的"计入应发"属性算，和手工发放项一视同仁
    let mut gross_pay = 0;
    for item in &items.inputs {
        if !item.in_gross {
            continue;
        }
        if let Some(&cents) = amounts.get(item.code.as_str()) {
            gross_pay = match item.kind {
                PayItemKind::Earning => add_cents(gross_pay, cents)?,
                PayItemKind::Deduction => sub_cents(gross_pay, cents)?,
                _ => gross_pay,
            };
        }
    }
    for adjustment in &employee.adjustments {
        if adjustment.in_gross {
            gross_pay = add_cents(gross_pay, adjustment.amount_cents)?;
        }
    }
    let gross_item = items.slot(PayFormula::Gross)?;
    amounts.insert(gross_item.code.clone(), gross_pay);

    // 第 6 步：代扣代缴社保公积金合计 Q = 勾了"计入社保合计"的扣款项之和 + 五个社保槽的金额。
    // 前一半是输进来的扣款项（L/N、没启用自动计算时的 K～P、使用者自定义的）；五个槽是公式项、
    // 不在 inputs 里，单独加上——被覆盖的槽已经按覆盖值写进 amounts，"其他单位缴 / 不缴"的槽没有数、按 0
    let mut social_total = 0;
    for item in &items.inputs {
        if item.kind == PayItemKind::Deduction
            && item.in_social_total
            && let Some(&cents) = amounts.get(item.code.as_str())
        {
            social_total = add_cents(social_total, cents)?;
        }
    }
    for slot in &social_slots {
        if let Some(&cents) = amounts.get(slot.code.as_str()) {
            social_total = add_cents(social_total, cents)?;
        }
    }
    let social_item = items.slot(PayFormula::SocialTotal)?;
    amounts.insert(social_item.code.clone(), social_total);

    // 第 7 步：个税 R
    // 7.1 名下的调整记录逐条防呆。保存时服务层已经拦过，这里防的是坏快照和坏数据
    for adjustment in &employee.adjustments {
        check_adjustment(adjustment)?;
    }
    // 7.2 本笔的三项：和"服务层从快照取回一笔的数"用同一个定义
    let mut current = tax_amounts(all_items, &employee.adjustments, &amounts)?;
    // 再加上本笔认领的专项附加扣除和其他扣除
    current.extra_deduction_cents = add_cents(
        current.extra_deduction_cents,
        tax_input.extra_deduction_cents,
    )?;
    // 7.3 同一期多笔：三项各自加上同一税款所属期里别的工资月份的同类数
    if let Some(sibling) = tax_input.sibling {
        current.income_cents = add_cents(current.income_cents, sibling.income_cents)?;
        current.special_deduction_cents = add_cents(
            current.special_deduction_cents,
            sibling.special_deduction_cents,
        )?;
        current.extra_deduction_cents =
            add_cents(current.extra_deduction_cents, sibling.extra_deduction_cents)?;
    }
    // 7.4 纳税年度的第一期：四项累计金额从零起算——没有以前的期，期初数也不该有，带着上一年的累计是期初数录错了年度。
    // 任职受雇月份数单独判：认领本期的这一笔之前本期没有别的笔，必须是 0；不认领时同期必有前一笔，恰好是 1
    // （它那一个月由服务层数进来，领域分册 3.1 第 5 条），再多的才是坏数据。不能拿整个 history 和全零比：
    // 1 月税款所属期里的第二笔（前一笔不计发的也一样）月份数就是 1，那是正常的
    if tax_period.is_first_of_year() {
        let history = &tax_input.history;
        let allowed_months = if tax_input.claims_month { 0 } else { 1 };
        let carried_over = history.income_cents != 0
            || history.special_deduction_cents != 0
            || history.extra_deduction_cents != 0
            || history.tax_paid_cents != 0;
        if carried_over || history.months_employed != allowed_months {
            return Err(DomainError::new(
                FIELD_TAX,
                format!(
                    "税款所属期 {} 是本纳税年度的第一期，累计数应当从零起算（任职受雇月份数应是 {allowed_months}）；\
                     请检查期初累计数是不是录到了这一年",
                    tax_period.display()
                ),
            ));
        }
    }
    // 7.5 没有认领本期的减除费用，同期却没有别的工资月份：装配出了问题
    if !tax_input.claims_month && tax_input.sibling.is_none() {
        return Err(DomainError::new(
            FIELD_TAX,
            "这一笔没有认领本期的减除费用，但同一税款所属期里没有别的工资月份；请重新取名单或检查这个月份的税款所属期",
        ));
    }
    // 7.6 系统数照算。被按扣缴端的数改过时算不出来照样进 problems，只是不采用
    let result = tax::tax_for_period(
        &tax_input.history,
        &current,
        tax_input.already_withheld_cents,
        tax_input.claims_month,
        &rules.tax,
    )?;
    let mut income_tax = result.this_tax_cents;
    // 7.7 采用改过的数。R 之外的改过编码在社保那一步已经换过了；overrides 里其余的编码忽略；同一个编码出现两次以后一次为准
    let tax_item = items.slot(PayFormula::IncomeTax)?;
    if let Some(&(_, replaced)) = employee
        .overrides
        .iter()
        .rev()
        .find(|(code, _)| code == &tax_item.code)
    {
        income_tax = replaced;
        overrides.push(tax_item.code.clone());
    }
    amounts.insert(tax_item.code.clone(), income_tax);

    // 第 8 步：扣款合计 S = Q + R；税后工资 T = J − S。改过的 R 就这样进 S、T 和后面的 U、V
    let deduction_total = add_cents(social_total, income_tax)?;
    let after_tax = sub_cents(gross_pay, deduction_total)?;
    let deduction_item = items.slot(PayFormula::DeductionTotal)?;
    amounts.insert(deduction_item.code.clone(), deduction_total);
    let after_tax_item = items.slot(PayFormula::AfterTax)?;
    amounts.insert(after_tax_item.code.clone(), after_tax);

    // 第 9 步：工会经费 U。基数 = T 或 J，再加上勾了"计入工会经费基数"、但还没有包含在 T 或 J 里的款项
    let base_is_gross = rules.union_fee.base == UnionBase::Gross;
    let mut union_base = if base_is_gross { gross_pay } else { after_tax };
    for item in &items.inputs {
        // 计入应发的已经在 T 和 J 里；没勾的不进基数
        if !item.in_union_base || item.in_gross {
            continue;
        }
        if let Some(&cents) = amounts.get(item.code.as_str()) {
            match item.kind {
                // 不计入应发的发放项：加
                PayItemKind::Earning => union_base = add_cents(union_base, cents)?,
                // 不计入应发的扣款项：减。基数取 J 时它一定还不在 J 里；取 T 时，在 Q 里的已经从 T 里减过了，不能再减
                PayItemKind::Deduction if base_is_gross || !item.in_social_total => {
                    union_base = sub_cents(union_base, cents)?;
                }
                _ => {}
            }
        }
    }
    for adjustment in &employee.adjustments {
        // 不计入应发的调整记录不在 S 里，对 T、J 两种基数都还没包含；补扣是负数，自然减基数
        if adjustment.in_union_base && !adjustment.in_gross {
            union_base = add_cents(union_base, adjustment.amount_cents)?;
        }
    }
    let union_fee = payroll::union_fee(union_base, &rules.union_fee)?;
    let union_item = items.slot(PayFormula::UnionFee)?;
    amounts.insert(union_item.code.clone(), union_fee);

    // 第 10 步：实发工资 V = T − U + 不计入应发的发放项 − 既不计入应发、也不在 Q 里的扣款项
    // + 不计入应发的调整记录（带符号，三种计税方式都一样，税款差额也在这一步进实发）。计入应发的已经在 J 里，不再加
    let mut net_pay = sub_cents(after_tax, union_fee)?;
    for item in &items.inputs {
        if item.in_gross {
            continue;
        }
        if let Some(&cents) = amounts.get(item.code.as_str()) {
            match item.kind {
                PayItemKind::Earning => net_pay = add_cents(net_pay, cents)?,
                // 在 Q 里的扣款项已经经 S 从 T 里减过了
                PayItemKind::Deduction if !item.in_social_total => {
                    net_pay = sub_cents(net_pay, cents)?;
                }
                _ => {}
            }
        }
    }
    for adjustment in &employee.adjustments {
        if !adjustment.in_gross {
            net_pay = add_cents(net_pay, adjustment.amount_cents)?;
        }
    }
    let net_item = items.slot(PayFormula::NetPay)?;
    amounts.insert(net_item.code.clone(), net_pay);

    // 第 11 步：实发小于 0 不是错，金额照算、照存。文字项只带回启用的文字项
    let texts = employee
        .texts
        .iter()
        .filter(|(code, _)| items.text_codes.contains(code.as_str()))
        .cloned()
        .collect();
    Ok(PayLineResult {
        employee_id: employee.employee_id,
        included: true,
        amounts,
        texts,
        overrides,
        net_cents: Some(net_pay),
    })
}

/// 第 4.5 步算一个社保槽的系统数。`Ok(None)` 是这一槽不出数（参保状态是"其他单位缴 / 不缴"）；
/// `Err` 是这个人的问题（没有参保信息、状态认不出、缺基数、比例没设置、金额超出能算的范围）。
///
/// 计算次序（总纲 2.2"每个公式只在最后一步取整一次"）：基数按上下限截断 → [`Decimal`] 精确乘个人比例
/// → 按槽那个项目的取整方式取整。大病医疗是参数里的固定金额、不乘基数；它的参保状态随医疗保险
/// （大病统筹跟着医保走，施工时定的口径）。参保月份不折算：起始月 ≤ 缴费月份就整月缴、整月扣
/// （0.2 第 10 条），折算系数在这一步根本不用。
fn social_slot_cents(
    formula: PayFormula,
    slot: &PayItem,
    employee: &EmployeePayInput,
    params: &social::SocialParams,
) -> Result<Option<i64>, DomainError> {
    // 槽 → 险种是固定的（二期第 2 步开发方案 1.2 的对照表）；大病槽的状态比医疗保险
    let (status_kind, base_kind) = match formula {
        PayFormula::SocialPension => (SocialKind::Pension, Some(SocialKind::Pension)),
        PayFormula::SocialUnemployment => {
            (SocialKind::Unemployment, Some(SocialKind::Unemployment))
        }
        PayFormula::SocialMedical => (SocialKind::Medical, Some(SocialKind::Medical)),
        PayFormula::SocialCriticalIllness => (SocialKind::Medical, None),
        PayFormula::SocialHpf => (SocialKind::Hpf, Some(SocialKind::Hpf)),
        // 只会被五个社保槽调用，其余的公式进不来
        _ => return Err(DomainError::general("程序的问题：社保槽的公式认不出")),
    };
    let field = item_field(&slot.code);
    let entry = employee
        .social
        .iter()
        .find(|entry| entry.kind == status_kind.as_str());
    let Some(entry) = entry else {
        return Err(DomainError::new(
            field,
            format!(
                "「{}」这一项算不出来：{}（工号 {}）本月没有{}的参保信息；请到参保信息里登记他各险种的参保状态，然后重新计算",
                slot.name,
                employee.name,
                employee.employee_no,
                status_kind.label()
            ),
        ));
    };
    let status = EnrollStatus::from_text(&entry.status).ok_or_else(|| {
        DomainError::new(
            field,
            format!(
                "「{}」这一项算不出来：{} 的参保状态「{}」认不出；请到参保信息里改正",
                slot.name, employee.name, entry.status
            ),
        )
    })?;
    if status != EnrollStatus::Own {
        // 其他单位缴的险种本单位不扣（答复③的口径）；不缴的更不扣
        return Ok(None);
    }
    if let Some(kind) = base_kind {
        // own：按基数和比例算。缺基数记成问题——漏扣比多扣难查，不按 0（0.2 第 11 条）
        let Some(base_cents) = entry.base_cents else {
            return Err(DomainError::new(
                field,
                format!(
                    "「{}」这一项算不出来：{}（工号 {}）的{}是本单位缴，但本缴费月份的缴费基数没有登记；请到缴费基数里登记，然后重新计算",
                    slot.name,
                    employee.name,
                    employee.employee_no,
                    kind.label()
                ),
            ));
        };
        let Some(rates) = params.rates.get(kind.as_str()) else {
            return Err(DomainError::new(
                field,
                format!(
                    "「{}」这一项算不出来：{}的个人缴费比例还没有设置；请到缴费参数里填入并核对，然后重新计算",
                    slot.name,
                    kind.label()
                ),
            ));
        };
        let Some(rate) = rates.person else {
            return Err(DomainError::new(
                field,
                format!(
                    "「{}」这一项算不出来：{}的个人缴费比例还没有设置；请到缴费参数里填入并核对，然后重新计算",
                    slot.name,
                    kind.label()
                ),
            ));
        };
        let product = social::contribution(base_cents, &social::bounds_of(params, kind), rate)?;
        Ok(Some(social::round_product(product, slot.rounding)?))
    } else {
        // 大病医疗固定加项：不乘基数
        Ok(Some(social::critical_illness_person(params)))
    }
}

/// 五个社保槽上启用的项目，按槽的固定顺序。没启用自动计算的库里这五个项目还是手工项，
/// 这个清单是空的——欠款的自动认定靠它区分"启用了"和"没启用"。
fn social_slot_items(items: &[PayItem]) -> Vec<&PayItem> {
    PayFormula::SOCIAL_SLOTS
        .iter()
        .filter_map(|formula| {
            items
                .iter()
                .find(|item| item.status == ItemStatus::Active && item.formula == Some(*formula))
        })
        .collect()
}

/// 一个人本月社保个人部分的应扣合计（五个槽之和，单位"分"；被"改为手工数"覆盖的槽按覆盖值，
/// "其他单位缴 / 不缴"的槽按 0）。与 [`compute_line`] 第 4.5 步是同一套公式与取整：
/// 缺参保信息、缺基数、比例没设置、状态认不出、金额超出能算的范围都报错——不猜。
///
/// 计发的人这一步的结果已经在他那一行的各槽金额里（第 6 步的 Q 也含它），服务层从行上取；
/// **不计发的人**算薪会跳过他、没有行，欠款的自动认定要用这个函数按同样的基数和参数算
/// （二期第 2 步开发方案 1.4.4：当月不计发但参保的人，个人部分全额记欠款）。
pub fn social_person_total(
    employee: &EmployeePayInput,
    items: &[PayItem],
    params: &social::SocialParams,
) -> Result<i64, DomainError> {
    let mut total = 0i64;
    for slot in social_slot_items(items) {
        let Some(formula) = slot.formula else {
            continue;
        };
        if let Some(cents) = social_slot_cents(formula, slot, employee, params)? {
            // 被覆盖的槽按覆盖值（与第 4.5 步同一条）
            let effective = employee
                .overrides
                .iter()
                .rev()
                .find(|(code, _)| code == &slot.code)
                .map_or(cents, |&(_, replaced)| replaced);
            total = total
                .checked_add(effective)
                .ok_or_else(|| DomainError::general(OUT_OF_RANGE))?;
        }
    }
    Ok(total)
}

/// 一行"扣掉社保个人部分之前"的实发（单位"分"）：把五个社保槽的金额加回实发——
/// 等于把社保从 Q 里扣掉再按第 8～10 步的式子拼回来，只用到 [`calculate`] 已经算出的格，精确到分。
/// 这个人不计发或算不出来（`net_cents` 为 `None`）时也是 `None`。
///
/// 欠款的自动认定只用它（二期第 2 步开发方案 0.3 假设 3、1.4.4）：实发为负而它不为负，
/// 说明是社保把实发压成负的，差额自动记欠款；它本身就是负的，负实发出在别的原因，
/// 照旧走"填手工说明或记欠扣补差"。判定只写这一处，服务层和测试都用它。
pub fn net_before_social(
    line: &PayLineResult,
    items: &[PayItem],
) -> Result<Option<i64>, DomainError> {
    let Some(net_cents) = line.net_cents else {
        return Ok(None);
    };
    let mut before = net_cents;
    for slot in social_slot_items(items) {
        if let Some(&cents) = line.amounts.get(slot.code.as_str()) {
            before = before
                .checked_add(cents)
                .ok_or_else(|| DomainError::general(OUT_OF_RANGE))?;
        }
    }
    Ok(Some(before))
}

/// 第 7 步对调整记录的四条防呆（领域分册 2.10 第 7 步；保存时服务层已经拦过，这里防的是坏快照和坏数据）。
/// `field` 都是 `adjustment`。
fn check_adjustment(adjustment: &AdjustmentInput) -> Result<(), DomainError> {
    // ① 单独计税第 1 步还没有做
    if adjustment.tax_method == TaxMethod::Separate {
        return Err(DomainError::new(
            FIELD_ADJUSTMENT,
            "「单独计税」第 1 步还没有做：请把这笔一次性发放的计税方式改成「并入当月」或「不计税」",
        ));
    }
    if adjustment.kind == AdjustmentKind::TaxDifference {
        // ② 税款差额只进实发：必须是不计税，不能勾"计入应发""计入工会经费基数"
        if adjustment.tax_method != TaxMethod::None
            || adjustment.in_gross
            || adjustment.in_union_base
        {
            return Err(DomainError::new(
                FIELD_ADJUSTMENT,
                "税款差额只能是不计税、不计入应发、不计入工会经费基数（它只进实发工资），请作废后重新登记",
            ));
        }
    } else if adjustment.tax_method == TaxMethod::None
        && (adjustment.in_gross || adjustment.in_union_base)
    {
        // ③ 别的不计税记录：不计税的款项不是新的收入，不进应发、不计工会经费
        return Err(DomainError::new(
            FIELD_ADJUSTMENT,
            "不计税的发放不能勾「计入应发」或「计入工会经费基数」，请修改这笔记录",
        ));
    }
    // ④ 不计税的要有名目（退票重发、退还多扣的税款……），以后查账才知道这笔钱是什么
    if adjustment.tax_method == TaxMethod::None && adjustment.category.is_none() {
        return Err(DomainError::new(
            FIELD_ADJUSTMENT,
            "不计税的发放要选一个名目，请修改这笔记录",
        ));
    }
    Ok(())
}

/// 一笔工资进个税的三项里"不含本笔认领的扣除额"的那部分：收入、专项扣除（税前扣除的三险一金）、来自工资项目的"其他扣除"。
/// [`calculate`] 第 7 步用它；服务层从已封账月份的快照里取回一笔的数（装配 `history`、`sibling` 时）也用它——
/// 同一个定义只写这一处，改了才不会一处改一处漏（二期开发方案 3.3，第 2 轮修订）。
///
/// - `items` 是这一笔用的工资项目和属性（含停用的，只看启用的）；`adjustments` 是这个人名下的调整记录；
///   `amounts` 是取整之后的各项金额（第 6 步之后的，或快照里存的那份）。
/// - **扣款项按计税属性计入，不筛来源**（二期第 2 步开发方案 1.2）：K/M/O/大病/公积金五个社保槽变成公式项之后，
///   靠这一条进累计专项扣除；第 1 步它们是手工项时走同一条路，结果一样。其余扣款项（公式、薪酬标准、手工三种来源）
///   也一视同仁——计税只看项目的"计入应发"和"计税属性"两个属性。算出来的七个结果项（应发工资、社保合计、个税、
///   扣款合计、税后工资、工会经费、实发工资）是这三项的去处，不进三项。
/// - 收入 = 应发工资 J + 不计入应发而计税属性是"计入应税收入"的发放项 + 并入当月、不计入应发的调整记录（带符号）。
///   勾了"计入应发"的调整已经在 J 里，不再加，否则重复计税；不计税的调整和税款差额不进来。
/// - 专项扣除 = 带"税前扣除的三险一金"属性的扣款项之和（不管在不在社保合计里）；其他扣除 = 带"其他扣除"属性的扣款项之和。
/// - `amounts` 里没有的编码按 0；不计发的人、算不出来的人 `amounts` 是空的，三项都是 0。
///   这里的 `extra_deduction_cents` 只有来自工资项目的"其他扣除"，本笔认领的扣除额由调用方另外加。
/// - 整数分相加，溢出 → `DomainError::general`。
pub fn tax_amounts(
    items: &[PayItem],
    adjustments: &[AdjustmentInput],
    amounts: &BTreeMap<String, i64>,
) -> Result<TaxPeriodAmounts, DomainError> {
    let mut income_cents = 0;
    let mut special_deduction_cents = 0;
    let mut extra_deduction_cents = 0;
    for item in items {
        if item.status != ItemStatus::Active {
            continue;
        }
        // 七个算出来的结果项是三项的去处，不进三项；其余的（三个公式发放项、五个社保槽、
        // 手工项和"年度薪酬"这类不带公式的项目）一视同仁
        if matches!(
            item.formula,
            Some(
                PayFormula::Gross
                    | PayFormula::SocialTotal
                    | PayFormula::IncomeTax
                    | PayFormula::DeductionTotal
                    | PayFormula::AfterTax
                    | PayFormula::UnionFee
                    | PayFormula::NetPay
            )
        ) {
            continue;
        }
        let Some(&cents) = amounts.get(item.code.as_str()) else {
            continue;
        };
        match item.kind {
            // 不计入应发而计税的发放项，任何来源都算
            PayItemKind::Earning
                if !item.in_gross && item.tax_attribute == TaxAttribute::Taxable =>
            {
                income_cents = add_cents(income_cents, cents)?;
            }
            PayItemKind::Deduction => match item.tax_attribute {
                TaxAttribute::PreTaxInsurance => {
                    special_deduction_cents = add_cents(special_deduction_cents, cents)?;
                }
                TaxAttribute::OtherDeduction => {
                    extra_deduction_cents = add_cents(extra_deduction_cents, cents)?;
                }
                TaxAttribute::None | TaxAttribute::Taxable => {}
            },
            PayItemKind::Input
            | PayItemKind::Subtotal
            | PayItemKind::Text
            | PayItemKind::Earning => {}
        }
    }
    // 应发工资 J 取算好的那一格（第 5 步存下的，或快照里的）
    for item in items {
        if item.status == ItemStatus::Active
            && item.formula == Some(PayFormula::Gross)
            && let Some(&cents) = amounts.get(item.code.as_str())
        {
            income_cents = add_cents(income_cents, cents)?;
        }
    }
    // 并入当月而没进 J 的调整记录：加进本期的收入。单独计税、不计税的都不进累计收入
    for adjustment in adjustments {
        if adjustment.tax_method == TaxMethod::Merged && !adjustment.in_gross {
            income_cents = add_cents(income_cents, adjustment.amount_cents)?;
        }
    }
    Ok(TaxPeriodAmounts {
        income_cents,
        special_deduction_cents,
        extra_deduction_cents,
    })
}

/// 整数"分"相加；溢出时报"金额超出系统能计算的范围"。
fn add_cents(left: i64, right: i64) -> Result<i64, DomainError> {
    left.checked_add(right)
        .ok_or_else(|| DomainError::general(OUT_OF_RANGE))
}

/// 整数"分"相减；溢出时同上。
fn sub_cents(left: i64, right: i64) -> Result<i64, DomainError> {
    left.checked_sub(right)
        .ok_or_else(|| DomainError::general(OUT_OF_RANGE))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dates::YearMonth;
    use crate::model::ItemStatus;
    use crate::pay_model::codes::pay_item as p;
    use crate::pay_model::{PayItemId, PayRuleId, RoundMethod, Rounding};
    use crate::pay_rule::{RULES, default_value, keys};
    use jiff::civil::Date;
    use serde_json::json;

    // ---------- 夹具（全部编造；金额单位"分"） ----------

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

    /// 预置项目的一行：编码、名称、种类、来源、公式槽、计入应发、计入社保合计、计税属性、取整、导出列。
    type Row = (
        &'static str,
        &'static str,
        PayItemKind,
        PaySource,
        Option<PayFormula>,
        bool,
        bool,
        TaxAttribute,
        Rounding,
        &'static str,
    );

    /// 总纲 3.4 的 25 个预置项目，默认属性（全部 builtin、启用，没有勾"计入工会经费基数"）。
    fn items() -> Vec<PayItem> {
        let none = TaxAttribute::None;
        let insurance = TaxAttribute::PreTaxInsurance;
        let cent = Rounding::Cent;
        let rows: [Row; 25] = [
            (
                p::EMPLOYEE_NO,
                "工号",
                PayItemKind::Text,
                PaySource::Employee,
                None,
                false,
                false,
                none,
                cent,
                "",
            ),
            (
                p::NAME,
                "姓名",
                PayItemKind::Text,
                PaySource::Employee,
                None,
                false,
                false,
                none,
                cent,
                "B",
            ),
            (
                p::DEPARTMENT,
                "部门名称",
                PayItemKind::Text,
                PaySource::Employee,
                None,
                false,
                false,
                none,
                cent,
                "C",
            ),
            (
                p::ID_NUMBER,
                "身份证号",
                PayItemKind::Text,
                PaySource::Employee,
                None,
                false,
                false,
                none,
                cent,
                "D",
            ),
            (
                p::ANNUAL_SALARY,
                "年度薪酬",
                PayItemKind::Input,
                PaySource::Standard,
                None,
                false,
                false,
                none,
                cent,
                "E",
            ),
            (
                p::FIXED_WAGE,
                "固定工资",
                PayItemKind::Earning,
                PaySource::Formula,
                Some(PayFormula::FixedFromAnnual),
                true,
                false,
                none,
                cent,
                "F",
            ),
            (
                p::ADVANCE_PERFORMANCE,
                "预发绩效",
                PayItemKind::Earning,
                PaySource::Formula,
                Some(PayFormula::AdvanceFromAnnual),
                true,
                false,
                none,
                cent,
                "G",
            ),
            (
                p::FIXED_AMOUNT,
                "固定发放额",
                PayItemKind::Earning,
                PaySource::Formula,
                Some(PayFormula::StandardAmount),
                true,
                false,
                none,
                cent,
                "",
            ),
            (
                p::ATTENDANCE_DEDUCTION,
                "考勤扣款",
                PayItemKind::Deduction,
                PaySource::Manual,
                None,
                true,
                false,
                none,
                cent,
                "H",
            ),
            (
                p::VILLAGE_ALLOWANCE,
                "驻村补贴",
                PayItemKind::Earning,
                PaySource::Manual,
                None,
                true,
                false,
                none,
                cent,
                "I",
            ),
            (
                p::GROSS_PAY,
                "应发工资",
                PayItemKind::Subtotal,
                PaySource::Formula,
                Some(PayFormula::Gross),
                false,
                false,
                none,
                cent,
                "J",
            ),
            (
                p::SOCIAL_PENSION,
                "代扣养老",
                PayItemKind::Deduction,
                PaySource::Manual,
                None,
                false,
                true,
                insurance,
                cent,
                "K",
            ),
            (
                p::SOCIAL_PENSION_OTHER,
                "代扣其他单位养老",
                PayItemKind::Deduction,
                PaySource::Manual,
                None,
                false,
                true,
                none,
                cent,
                "L",
            ),
            (
                p::SOCIAL_UNEMPLOYMENT,
                "代扣失业",
                PayItemKind::Deduction,
                PaySource::Manual,
                None,
                false,
                true,
                insurance,
                cent,
                "M",
            ),
            (
                p::SOCIAL_UNEMPLOYMENT_OTHER,
                "代扣其他单位失业",
                PayItemKind::Deduction,
                PaySource::Manual,
                None,
                false,
                true,
                none,
                cent,
                "N",
            ),
            (
                p::SOCIAL_MEDICAL,
                "代扣医疗基本险",
                PayItemKind::Deduction,
                PaySource::Manual,
                None,
                false,
                true,
                insurance,
                cent,
                "O",
            ),
            (
                p::SOCIAL_CRITICAL_ILLNESS,
                "大病医疗（固定金额）",
                PayItemKind::Deduction,
                PaySource::Manual,
                None,
                false,
                true,
                insurance,
                cent,
                "O",
            ),
            (
                p::SOCIAL_HPF,
                "代缴公积金",
                PayItemKind::Deduction,
                PaySource::Manual,
                None,
                false,
                true,
                insurance,
                Rounding::Yuan(RoundMethod::HalfUp),
                "P",
            ),
            (
                p::SOCIAL_TOTAL,
                "代扣代缴社保公积金合计",
                PayItemKind::Subtotal,
                PaySource::Formula,
                Some(PayFormula::SocialTotal),
                false,
                false,
                none,
                cent,
                "Q",
            ),
            (
                p::INCOME_TAX,
                "代扣个人所得税",
                PayItemKind::Deduction,
                PaySource::Formula,
                Some(PayFormula::IncomeTax),
                false,
                false,
                none,
                cent,
                "R",
            ),
            (
                p::DEDUCTION_TOTAL,
                "扣款合计",
                PayItemKind::Subtotal,
                PaySource::Formula,
                Some(PayFormula::DeductionTotal),
                false,
                false,
                none,
                cent,
                "S",
            ),
            (
                p::AFTER_TAX,
                "税后工资",
                PayItemKind::Subtotal,
                PaySource::Formula,
                Some(PayFormula::AfterTax),
                false,
                false,
                none,
                cent,
                "T",
            ),
            (
                p::UNION_FEE,
                "代扣工会经费",
                PayItemKind::Deduction,
                PaySource::Formula,
                Some(PayFormula::UnionFee),
                false,
                false,
                none,
                cent,
                "U",
            ),
            (
                p::NET_PAY,
                "实发工资",
                PayItemKind::Subtotal,
                PaySource::Formula,
                Some(PayFormula::NetPay),
                false,
                false,
                none,
                cent,
                "V",
            ),
            (
                p::REMARK,
                "备注",
                PayItemKind::Text,
                PaySource::Manual,
                None,
                false,
                false,
                none,
                cent,
                "W",
            ),
        ];
        rows.iter()
            .copied()
            .enumerate()
            .map(
                |(
                    ix,
                    (
                        code,
                        name,
                        kind,
                        source,
                        formula,
                        in_gross,
                        in_social_total,
                        tax_attribute,
                        rounding,
                        export_column,
                    ),
                )| {
                    PayItem {
                        id: PayItemId(ix as i64 + 1),
                        code: (*code).to_string(),
                        name: (*name).to_string(),
                        kind,
                        source,
                        formula,
                        in_gross,
                        in_social_total,
                        tax_attribute,
                        in_union_base: false,
                        rounding,
                        export_column: (*export_column).to_string(),
                        export_header: String::new(),
                        sort_order: ix as u32,
                        status: ItemStatus::Active,
                        builtin: true,
                        note: String::new(),
                    }
                },
            )
            .collect()
    }

    /// 一个使用者后来加的手工扣款项（企业年金之类的"其他扣除"）：不进应发、不进社保合计。
    fn custom_deduction(id: i64, code: &str, name: &str, tax_attribute: TaxAttribute) -> PayItem {
        PayItem {
            id: PayItemId(id),
            code: code.to_string(),
            name: name.to_string(),
            kind: PayItemKind::Deduction,
            source: PaySource::Manual,
            formula: None,
            in_gross: false,
            in_social_total: false,
            tax_attribute,
            in_union_base: false,
            rounding: Rounding::Cent,
            export_column: String::new(),
            export_header: String::new(),
            sort_order: 90,
            status: ItemStatus::Active,
            builtin: false,
            note: String::new(),
        }
    }

    /// 改一个项目的属性。
    fn with_item(items: &[PayItem], code: &str, change: impl FnOnce(&mut PayItem)) -> Vec<PayItem> {
        let mut items = items.to_vec();
        let item = items
            .iter_mut()
            .find(|item| item.code == code)
            .expect("有这个项目");
        change(item);
        items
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

    /// 每个有参考值的键各一版，都从 `from` 起生效。
    fn reference_rules(from: YearMonth) -> Vec<PayRule> {
        let mut rules = Vec::new();
        for spec in RULES {
            if let Some(value) = default_value(spec.key) {
                rules.push(rule(rules.len() as i64 + 1, spec.key, from, value));
            }
        }
        rules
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

    /// 个税上下文全零、认领月份：服务层给"纳税年度第一期、之前没发过、本期也没有别的工资月份"的人装配出来的样子。
    const ZERO: EmployeeTaxContext = EmployeeTaxContext {
        history: TaxHistory {
            income_cents: 0,
            special_deduction_cents: 0,
            extra_deduction_cents: 0,
            tax_paid_cents: 0,
            months_employed: 0,
        },
        sibling: None,
        already_withheld_cents: 0,
        claims_month: true,
        extra_deduction_cents: 0,
        agent_tax_cents: None,
    };

    /// 一个人：有名单口径和一段 2027-01 起生效的薪酬标准，整月在职、计发；手工项、调整记录由调用方加。
    fn employee(
        id: i64,
        employee_no: &str,
        name: &str,
        method: PayMethod,
        amount_cents: i64,
    ) -> EmployeePayInput {
        EmployeePayInput {
            employee_id: EmployeeId(id),
            employee_no: employee_no.to_string(),
            name: name.to_string(),
            department_name: "综合部".to_string(),
            member_id: Some(PayMemberId(id)),
            pay_method: method,
            included: true,
            standard: Some(StandardRef {
                id: id * 10,
                effective_from: ym(2027, 1),
                amount_cents,
            }),
            employed: None,
            manual: Vec::new(),
            texts: Vec::new(),
            adjustments: Vec::new(),
            overrides: Vec::new(),
            social: Vec::new(),
            tax: ZERO,
        }
    }

    /// 甲、乙、丁的五险一金：养老 800.00、失业 20.00、医疗基本险 100.00、大病 1.00，公积金 1,234.56
    /// （到元、四舍五入后是 1,235.00）；丙的公积金是 300.00。
    fn social(full_hpf: bool) -> Vec<(String, Option<i64>)> {
        let hpf = if full_hpf { 123_456 } else { 30_000 };
        vec![
            (p::SOCIAL_PENSION.to_string(), Some(80_000)),
            (p::SOCIAL_UNEMPLOYMENT.to_string(), Some(2_000)),
            (p::SOCIAL_MEDICAL.to_string(), Some(10_000)),
            (p::SOCIAL_CRITICAL_ILLNESS.to_string(), Some(100)),
            (p::SOCIAL_HPF.to_string(), Some(hpf)),
        ]
    }

    /// 乙：年薪制 360,000.00；考勤扣款 300.00、驻村补贴 500.00；比甲多了其他单位养老 100.00；专项附加扣除 2,000.00。
    fn yi() -> EmployeePayInput {
        let mut yi = employee(2, "T0002", "某乙", PayMethod::Annual, 36_000_000);
        let mut manual = vec![
            (p::ATTENDANCE_DEDUCTION.to_string(), Some(30_000)),
            (p::VILLAGE_ALLOWANCE.to_string(), Some(50_000)),
            (p::SOCIAL_PENSION_OTHER.to_string(), Some(10_000)),
        ];
        manual.extend(social(true));
        yi.manual = manual;
        yi.texts = vec![(p::REMARK.to_string(), "三月起执行新标准".to_string())];
        yi.tax.extra_deduction_cents = 200_000;
        yi
    }

    /// 甲：年薪制 180,000.00；专项附加扣除 2,000.00。
    fn jia() -> EmployeePayInput {
        let mut jia = employee(1, "T0001", "某甲", PayMethod::Annual, 18_000_000);
        jia.manual = social(true);
        jia.tax.extra_deduction_cents = 200_000;
        jia
    }

    /// 甲，没有扣除记录（手工项照旧）。
    fn jia_no_deduction_record() -> EmployeePayInput {
        let mut jia = jia();
        jia.tax.extra_deduction_cents = 0;
        jia
    }

    /// 甲，手工项全空、没有扣除记录（L18、L19 用）。
    fn jia_bare() -> EmployeePayInput {
        let mut jia = jia_no_deduction_record();
        jia.manual.clear();
        jia
    }

    /// 丙：固定月金额 3,000.00；公积金 300.00；没有扣除记录。
    fn bing() -> EmployeePayInput {
        let mut bing = employee(3, "T0003", "某丙", PayMethod::Monthly, 300_000);
        bing.manual = social(false);
        bing
    }

    /// 丁：固定月金额 1,500.00；五险一金和甲一样多，实发为负。
    fn ding() -> EmployeePayInput {
        let mut ding = employee(4, "T0004", "某丁", PayMethod::Monthly, 150_000);
        ding.manual = social(true);
        ding
    }

    /// 戊：有名单口径，没有薪酬标准。
    fn wu() -> EmployeePayInput {
        let mut wu = employee(5, "T0005", "某戊", PayMethod::Annual, 0);
        wu.standard = None;
        wu
    }

    /// 己：不计发；个税上下文按服务层的做法整个装配成零。
    fn ji() -> EmployeePayInput {
        let mut ji = employee(6, "T0006", "某己", PayMethod::Annual, 18_000_000);
        ji.included = false;
        ji.manual = vec![(p::VILLAGE_ALLOWANCE.to_string(), Some(50_000))];
        ji.texts = vec![(p::REMARK.to_string(), "本月停发".to_string())];
        ji
    }

    /// 2027-03 的工资月份，税款所属期 2027-04（次月发放），预置项目和参考参数。
    fn period(employees: Vec<EmployeePayInput>) -> PeriodInput {
        PeriodInput {
            month: pay(2027, 3),
            tax_period: tax(2027, 4),
            items: items(),
            rules: reference_rules(ym(2027, 1)),
            employees,
        }
    }

    /// 一笔调整记录：一次性发放、名目按计税方式给（不计税时是"退票重发"）、两个勾选都不勾；
    /// 要补发、补扣、税款差额或者要勾选时，只改那一个字段。
    fn adj(id: i64, amount_cents: i64, tax_method: TaxMethod) -> AdjustmentInput {
        AdjustmentInput {
            id,
            kind: AdjustmentKind::OneOff,
            amount_cents,
            tax_method,
            category: (tax_method == TaxMethod::None).then_some(NoTaxCategory::Reissue),
            in_gross: false,
            in_union_base: false,
        }
    }

    /// 改一笔调整记录的某几栏。
    fn patched(
        adjustment: AdjustmentInput,
        change: impl FnOnce(&mut AdjustmentInput),
    ) -> AdjustmentInput {
        let mut adjustment = adjustment;
        change(&mut adjustment);
        adjustment
    }

    /// L5 那一笔：补发 10,000.00，并入当月、不计入应发。
    fn back_pay() -> AdjustmentInput {
        patched(adj(31, 1_000_000, TaxMethod::Merged), |a| {
            a.kind = AdjustmentKind::BackPay;
        })
    }

    /// 把某个人某一项手工录入的数换成别的。
    fn retype(
        employee: &EmployeePayInput,
        code: &str,
        value: Option<i64>,
    ) -> Vec<(String, Option<i64>)> {
        employee
            .manual
            .iter()
            .map(|(entry, old)| (entry.clone(), if entry == code { value } else { *old }))
            .collect()
    }

    /// 一份累计数。
    fn hist(income: i64, special: i64, extra: i64, paid: i64, months: u32) -> TaxHistory {
        TaxHistory {
            income_cents: income,
            special_deduction_cents: special,
            extra_deduction_cents: extra,
            tax_paid_cents: paid,
            months_employed: months,
        }
    }

    /// 乙第一笔（L1）进个税的三项：收入 17,600.00、专项扣除 2,156.00、其他扣除 2,000.00（专项附加扣除）。
    const NORMAL: TaxPeriodAmounts = TaxPeriodAmounts {
        income_cents: 1_760_000,
        special_deduction_cents: 215_600,
        extra_deduction_cents: 200_000,
    };

    /// 按编号取一行。
    fn line_of(output: &PeriodOutput, id: i64) -> &PayLineResult {
        output
            .lines
            .iter()
            .find(|line| line.employee_id == EmployeeId(id))
            .expect("名单里有这个人")
    }

    /// 取一行里某一格的数。
    fn cents(output: &PeriodOutput, id: i64, code: &str) -> i64 {
        *line_of(output, id).amounts.get(code).expect("这一格有数")
    }

    /// 某个人的那一条问题；没有是 `None`。
    fn problem_of(output: &PeriodOutput, id: i64) -> Option<&PayProblem> {
        output
            .problems
            .iter()
            .find(|problem| problem.employee_id == EmployeeId(id))
    }

    /// 整月只有这个人的那一条问题，取出来。
    fn the_problem(output: &PeriodOutput, id: i64) -> &PayProblem {
        assert_eq!(
            output.problems.len(),
            1,
            "恰好一个人算不出来：{:?}",
            output.problems
        );
        let problem = problem_of(output, id).expect("这个人在 problems 里");
        assert_eq!(problem.employee_id, EmployeeId(id));
        problem
    }

    /// 断言这些编码的数等于给的值。
    fn assert_cents(map: &BTreeMap<String, i64>, expected: &[(&str, i64)]) {
        for (code, want) in expected {
            assert_eq!(
                map.get(*code),
                Some(want),
                "{code} 的金额应为 {want}，实际 {:?}",
                map.get(*code)
            );
        }
    }

    /// 断言这些编码不在里面。
    fn assert_absent(map: &BTreeMap<String, i64>, codes: &[&str]) {
        for code in codes {
            assert_eq!(map.get(*code), None, "{code} 不该有数");
        }
    }

    /// 领域分册 4.6 那张表的九列；`None` 表示这一格没有数（固定月金额的人没有固定工资和预发绩效）。
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    struct Nine {
        fixed_wage: Option<i64>,
        advance_performance: Option<i64>,
        gross_pay: i64,
        social_total: i64,
        income_tax: i64,
        deduction_total: i64,
        after_tax: i64,
        union_fee: i64,
        net_pay: i64,
    }

    /// 整行核对九列，`net_cents` 等于实发工资。
    fn assert_nine(line: &PayLineResult, expected: &Nine) {
        let columns: [(&str, Option<i64>); 9] = [
            (p::FIXED_WAGE, expected.fixed_wage),
            (p::ADVANCE_PERFORMANCE, expected.advance_performance),
            (p::GROSS_PAY, Some(expected.gross_pay)),
            (p::SOCIAL_TOTAL, Some(expected.social_total)),
            (p::INCOME_TAX, Some(expected.income_tax)),
            (p::DEDUCTION_TOTAL, Some(expected.deduction_total)),
            (p::AFTER_TAX, Some(expected.after_tax)),
            (p::UNION_FEE, Some(expected.union_fee)),
            (p::NET_PAY, Some(expected.net_pay)),
        ];
        for (code, want) in columns {
            assert_eq!(
                line.amounts.get(code),
                want.as_ref(),
                "{code} 的金额应为 {want:?}，实际 {:?}",
                line.amounts.get(code)
            );
        }
        assert_eq!(
            line.net_cents,
            Some(expected.net_pay),
            "实发工资 net_cents 不对"
        );
    }

    /// 一个人算完之后取那一行（出了问题直接报出来，带着问题的文字）。
    fn computed(input: &PeriodInput, id: i64) -> PayLineResult {
        let output = calculate(input).expect("整月算得出来");
        assert!(
            problem_of(&output, id).is_none(),
            "这个人不该算不出来：{:?}",
            problem_of(&output, id)
        );
        line_of(&output, id).clone()
    }

    /// 用乙的两格发薪项（年薪 360,000.00 × 40% ÷ 12 = 12,000.00、× 60% × 30% ÷ 12 = 5,400.00）
    /// 和给的七列拼出一行期望值。固定月金额的人没有固定工资和预发绩效，那几行各写各的。
    const fn yi_nine(
        gross_pay: i64,
        social_total: i64,
        income_tax: i64,
        deduction_total: i64,
        after_tax: i64,
        union_fee: i64,
        net_pay: i64,
    ) -> Nine {
        Nine {
            fixed_wage: Some(1_200_000),
            advance_performance: Some(540_000),
            gross_pay,
            social_total,
            income_tax,
            deduction_total,
            after_tax,
            union_fee,
            net_pay,
        }
    }

    // ---------- 整行的期望值（领域分册 4.6 的表） ----------

    #[test]
    fn annual_employee_gets_every_column() {
        // L1
        let output = calculate(&period(vec![yi()])).expect("乙算得出来");
        assert!(output.problems.is_empty(), "{:?}", output.problems);
        let line = line_of(&output, 2);
        assert!(line.included);
        assert!(line.overrides.is_empty());
        assert_nine(
            line,
            &yi_nine(
                1_760_000, 225_600, 25_332, 250_932, 1_509_068, 7_500, 1_501_568,
            ),
        );
        assert_cents(
            &line.amounts,
            &[
                (p::ANNUAL_SALARY, 36_000_000),
                (p::ATTENDANCE_DEDUCTION, 30_000),
                (p::VILLAGE_ALLOWANCE, 50_000),
                (p::SOCIAL_PENSION, 80_000),
                (p::SOCIAL_PENSION_OTHER, 10_000),
                (p::SOCIAL_UNEMPLOYMENT, 2_000),
                (p::SOCIAL_MEDICAL, 10_000),
                (p::SOCIAL_CRITICAL_ILLNESS, 100),
                // 录入 1,234.56，到元、四舍五入
                (p::SOCIAL_HPF, 123_500),
            ],
        );
        assert_absent(&line.amounts, &[p::FIXED_AMOUNT]);
        assert_eq!(
            line.texts.get(p::REMARK).map(String::as_str),
            Some("三月起执行新标准")
        );
        // 只有他一个人，合计就是他那一行
        assert_eq!(output.totals, line.amounts);
    }

    #[test]
    fn monthly_employee_has_only_the_fixed_amount() {
        // L3
        let line = computed(&period(vec![bing()]), 3);
        assert_cents(&line.amounts, &[(p::FIXED_AMOUNT, 300_000)]);
        assert_absent(
            &line.amounts,
            &[p::ANNUAL_SALARY, p::FIXED_WAGE, p::ADVANCE_PERFORMANCE],
        );
        assert_nine(
            &line,
            &Nine {
                fixed_wage: None,
                advance_performance: None,
                gross_pay: 300_000,
                social_total: 122_100,
                income_tax: 0,
                deduction_total: 122_100,
                after_tax: 177_900,
                union_fee: 900,
                net_pay: 177_000,
            },
        );
    }

    #[test]
    fn village_allowance_is_in_gross_and_attendance_is_subtracted() {
        // L1，默认口径问题 3、4
        let output = calculate(&period(vec![yi()])).expect("乙算得出来");
        assert_eq!(
            cents(&output, 2, p::GROSS_PAY),
            1_200_000 + 540_000 + 50_000 - 30_000
        );
        assert_eq!(cents(&output, 2, p::ATTENDANCE_DEDUCTION), 30_000);
        assert_eq!(cents(&output, 2, p::VILLAGE_ALLOWANCE), 50_000);
    }

    #[test]
    fn other_unit_insurance_is_in_social_total_but_not_in_tax_deduction() {
        // L1；问题 6："其他单位代缴"的两项进 Q，不进累计专项扣除
        let output = calculate(&period(vec![yi()])).expect("乙算得出来");
        assert_eq!(
            cents(&output, 2, p::SOCIAL_TOTAL),
            225_600,
            "含其他单位养老 100.00"
        );
        assert_eq!(cents(&output, 2, p::INCOME_TAX), 25_332);

        // 另一项"其他单位代缴"（其他单位失业 50.00）同理：进 Q，不进专项扣除，R 不变
        let mut input = period(vec![yi()]);
        input.employees[0]
            .manual
            .push((p::SOCIAL_UNEMPLOYMENT_OTHER.to_string(), Some(5_000)));
        let line = computed(&input, 2);
        assert_nine(
            &line,
            &yi_nine(
                1_760_000, 230_600, 25_332, 255_932, 1_504_068, 7_500, 1_496_568,
            ),
        );

        // 把其他单位养老改成"税前扣除的三险一金"：专项扣除多 100.00，累计应纳税所得额 8,344.00 × 3%
        let mut input = period(vec![yi()]);
        input.items = with_item(&input.items, p::SOCIAL_PENSION_OTHER, |item| {
            item.tax_attribute = TaxAttribute::PreTaxInsurance;
        });
        let line = computed(&input, 2);
        assert_nine(
            &line,
            &yi_nine(
                1_760_000, 225_600, 25_032, 250_632, 1_509_368, 7_500, 1_501_868,
            ),
        );
    }

    #[test]
    fn merged_back_pay_raises_tax_but_not_gross() {
        // L5：补发 10,000.00，并入当月、不计入应发
        let mut input = period(vec![yi()]);
        input.employees[0].adjustments = vec![back_pay()];
        let line = computed(&input, 2);
        assert_nine(
            &line,
            &yi_nine(
                1_760_000, 225_600, 55_332, 280_932, 1_479_068, 7_400, 2_471_668,
            ),
        );
        // 应发和 L1 一样；税多 10,000.00 × 3%；实发多 10,000.00 − 300.00 − 1.00（工会经费的差别）
        assert_eq!(line.amounts.get(p::GROSS_PAY), Some(&1_760_000));
        assert_eq!(line.amounts.get(p::INCOME_TAX), Some(&55_332));
        assert_eq!(line.net_cents, Some(1_501_568 + 970_100));
    }

    #[test]
    fn merged_back_pay_marked_in_gross_is_not_taxed_twice() {
        // L6：同一笔补发勾了"计入应发"——只进一次应发、也只计一次税
        let mut input = period(vec![yi()]);
        input.employees[0].adjustments = vec![patched(back_pay(), |a| a.in_gross = true)];
        let line = computed(&input, 2);
        assert_nine(
            &line,
            &yi_nine(
                2_760_000, 225_600, 55_332, 280_932, 2_479_068, 12_400, 2_466_668,
            ),
        );
    }

    #[test]
    fn untaxable_payments_change_net_pay_only() {
        // L7：退票重发 5,000.00、补扣欠扣 −200.00，都不计税
        let mut input = period(vec![yi()]);
        input.employees[0].adjustments = vec![
            patched(adj(41, 500_000, TaxMethod::None), |a| {
                a.kind = AdjustmentKind::BackPay;
            }),
            patched(adj(42, -20_000, TaxMethod::None), |a| {
                a.kind = AdjustmentKind::BackDeduct;
                a.category = Some(NoTaxCategory::Arrears);
            }),
        ];
        let line = computed(&input, 2);
        assert_nine(
            &line,
            &yi_nine(
                1_760_000, 225_600, 25_332, 250_932, 1_509_068, 7_500, 1_981_568,
            ),
        );
        assert_eq!(line.net_cents, Some(1_509_068 - 7_500 + 500_000 - 20_000));
    }

    #[test]
    fn adjustment_flagged_for_union_base_joins_the_base() {
        // L20：L5 的补发勾了"计入工会经费基数"
        let mut input = period(vec![yi()]);
        input.employees[0].adjustments = vec![patched(back_pay(), |a| a.in_union_base = true)];
        let line = computed(&input, 2);
        assert_nine(
            &line,
            // 基数 14,790.68 + 10,000.00 = 24,790.68 → 24,790.00 × 0.5% = 123.95 → 124.00
            &yi_nine(
                1_760_000, 225_600, 55_332, 280_932, 1_479_068, 12_400, 2_466_668,
            ),
        );
        // 同一条记录不勾时是 L5 的 74.00
        input.employees[0].adjustments[0].in_union_base = false;
        let unflagged = computed(&input, 2);
        assert_eq!(unflagged.amounts.get(p::UNION_FEE), Some(&7_400));
        assert_eq!(unflagged.net_cents, Some(2_471_668));
    }

    #[test]
    fn tax_difference_changes_net_pay_only() {
        // L21、L21b：税款差额只进实发
        let base = computed(&period(vec![yi()]), 2).amounts;
        let refund = patched(adj(51, 50_000, TaxMethod::None), |a| {
            a.kind = AdjustmentKind::TaxDifference;
            a.category = Some(NoTaxCategory::RefundTax);
        });
        let collect = patched(adj(52, -30_000, TaxMethod::None), |a| {
            a.kind = AdjustmentKind::TaxDifference;
            a.category = Some(NoTaxCategory::CollectTax);
        });
        for (difference, expected_net) in [(refund, 1_551_568), (collect, 1_471_568)] {
            let mut input = period(vec![yi()]);
            input.employees[0].adjustments = vec![difference];
            let line = computed(&input, 2);
            let mut expected = base.clone();
            expected.insert(p::NET_PAY.to_string(), expected_net);
            assert_eq!(line.amounts, expected, "两种都只有实发和 L1 不一样");
            assert_eq!(line.net_cents, Some(expected_net));
        }
    }

    #[test]
    fn manual_other_deduction_item_lowers_tax_but_not_social_total() {
        // L22：手工项"企业年金"100.00，扣款项、计税属性"其他扣除"、不进应发、不进社保合计
        let mut input = period(vec![yi()]);
        input.items.push(custom_deduction(
            90,
            "custom_annuity",
            "企业年金",
            TaxAttribute::OtherDeduction,
        ));
        input.employees[0]
            .manual
            .push(("custom_annuity".to_string(), Some(10_000)));
        let line = computed(&input, 2);
        assert_cents(&line.amounts, &[("custom_annuity", 10_000)]);
        assert_nine(
            &line,
            // 累计应纳税所得额 8,344.00 × 3%，比 L1 少 3.00；Q 不变；在实发里扣
            &yi_nine(
                1_760_000, 225_600, 25_032, 250_632, 1_509_368, 7_500, 1_491_868,
            ),
        );
    }

    // ---------- 本笔的三项、改过的 R、折算、同期多笔 ----------

    #[test]
    fn tax_amounts_match_what_step_7_uses() {
        // 每一份输入算一遍，再拿算完的 amounts 调 tax_amounts：三项要和第 7 步传给 tax_for_period 的一致
        let mut l5 = period(vec![yi()]);
        l5.employees[0].adjustments = vec![back_pay()];
        let mut l6 = period(vec![yi()]);
        l6.employees[0].adjustments = vec![patched(back_pay(), |a| a.in_gross = true)];
        let mut l7 = period(vec![yi()]);
        l7.employees[0].adjustments = vec![
            patched(adj(41, 500_000, TaxMethod::None), |a| {
                a.kind = AdjustmentKind::BackPay;
            }),
            patched(adj(42, -20_000, TaxMethod::None), |a| {
                a.kind = AdjustmentKind::BackDeduct;
                a.category = Some(NoTaxCategory::Arrears);
            }),
        ];
        let mut l22 = period(vec![yi()]);
        l22.items.push(custom_deduction(
            90,
            "custom_annuity",
            "企业年金",
            TaxAttribute::OtherDeduction,
        ));
        l22.employees[0]
            .manual
            .push(("custom_annuity".to_string(), Some(10_000)));

        // 依次是 L1、L5、L6、L7、L22，每行是：输入、进个税的收入、手工的其他扣除、系统算出的 R
        let cases = [
            (period(vec![yi()]), 1_760_000, 0, 25_332),
            (l5, 2_760_000, 0, 55_332),
            (l6, 2_760_000, 0, 55_332),
            (l7, 1_760_000, 0, 25_332),
            (l22, 1_760_000, 10_000, 25_032),
        ];
        for (input, income, other, income_tax) in cases {
            let line = computed(&input, 2);
            let amounts = tax_amounts(&input.items, &input.employees[0].adjustments, &line.amounts)
                .expect("三项算得出来");
            assert_eq!(
                amounts,
                TaxPeriodAmounts {
                    income_cents: income,
                    special_deduction_cents: 215_600,
                    extra_deduction_cents: other,
                }
            );
            // 第 7 步用的正是这三项：收入 − 专项扣除 −（手工的其他扣除 + 本笔认领的 2,000.00）
            // − 一个月的减除费用 5,000.00，都在 3% 那一级
            assert_eq!(
                (income - 215_600 - other - 200_000 - 500_000) * 3,
                income_tax * 100
            );
            assert_eq!(line.amounts.get(p::INCOME_TAX), Some(&income_tax));
        }

        // 手工发放项（驻村补贴）不计入应发、计税属性是"计入应税收入"：不进 J、进实发、进计税收入
        let mut input = period(vec![yi()]);
        input.items = with_item(&input.items, p::VILLAGE_ALLOWANCE, |item| {
            item.in_gross = false;
            item.tax_attribute = TaxAttribute::Taxable;
        });
        let line = computed(&input, 2);
        assert_eq!(line.amounts.get(p::GROSS_PAY), Some(&1_710_000));
        assert_eq!(line.net_cents, Some(1_501_768));
        // 收入还是 17,600.00 的口径，所以 R 和 L1 一样
        assert_eq!(line.amounts.get(p::INCOME_TAX), Some(&25_332));
        let amounts = tax_amounts(&input.items, &input.employees[0].adjustments, &line.amounts)
            .expect("三项算得出来");
        assert_eq!(
            amounts,
            TaxPeriodAmounts {
                income_cents: 1_760_000,
                special_deduction_cents: 215_600,
                extra_deduction_cents: 0,
            }
        );

        // 不计发的己：三项都是 0
        let input = period(vec![ji(), yi()]);
        let output = calculate(&input).expect("整月算得出来");
        let amounts =
            tax_amounts(&input.items, &[], &line_of(&output, 6).amounts).expect("三项算得出来");
        assert_eq!(amounts, TaxPeriodAmounts::default());
    }

    #[test]
    fn formula_earning_outside_gross_is_still_paid_and_taxed_by_its_attribute() {
        // 固定工资的"计入应发"关掉、计税属性改成"计入应税收入"：公式发放项和手工发放项一视同仁
        // （第 3 轮修订）——不进 J、进实发、进计税收入，不会因为它是公式算出来的就漏税
        let mut input = period(vec![yi()]);
        input.items = with_item(&input.items, p::FIXED_WAGE, |item| {
            item.in_gross = false;
            item.tax_attribute = TaxAttribute::Taxable;
        });
        let line = computed(&input, 2);
        // J = 预发绩效 5,400.00 + 驻村补贴 500.00 − 考勤扣款 300.00
        assert_nine(
            &line,
            &Nine {
                fixed_wage: Some(1_200_000),
                advance_performance: Some(540_000),
                gross_pay: 560_000,
                social_total: 225_600,
                // 计税收入 = J + 固定工资 = 17,600.00，和 L1 一样，R 也一样
                income_tax: 25_332,
                deduction_total: 250_932,
                after_tax: 309_068,
                union_fee: 1_500,
                // 实发 = T − U + 固定工资
                net_pay: 1_507_568,
            },
        );
        let amounts = tax_amounts(&input.items, &[], &line.amounts).expect("三项算得出来");
        assert_eq!(amounts.income_cents, 1_760_000);
    }

    #[test]
    fn a_formula_earning_outside_gross_and_untaxed_is_paid_without_tax() {
        // "不计入应发、与计税无关"的公式发放项是合法的组合（照发不计税）：不报问题，只是不计税
        let mut input = period(vec![yi()]);
        input.items = with_item(&input.items, p::FIXED_WAGE, |item| item.in_gross = false);
        let line = computed(&input, 2);
        assert_nine(
            &line,
            &Nine {
                fixed_wage: Some(1_200_000),
                advance_performance: Some(540_000),
                gross_pay: 560_000,
                social_total: 225_600,
                // 5,600.00 − 2,156.00 − 2,000.00 − 5,000.00 < 0
                income_tax: 0,
                deduction_total: 225_600,
                after_tax: 334_400,
                union_fee: 1_700,
                net_pay: 1_532_700,
            },
        );
    }

    #[test]
    fn overridden_tax_is_kept_and_downstream_follows_it() {
        // L8：R 按扣缴端的数改成 300.00，S、T、U、V 和合计都按改过的 R 算
        let mut input = period(vec![yi()]);
        input.employees[0]
            .overrides
            .push((p::INCOME_TAX.to_string(), 30_000));
        // 别的编码出现也忽略；扣缴端的数只记在快照里，不参与计算
        input.employees[0]
            .overrides
            .push((p::GROSS_PAY.to_string(), 1));
        input.employees[0].tax.agent_tax_cents = Some(99_999);
        let output = calculate(&input).expect("乙算得出来");
        assert!(output.problems.is_empty(), "{:?}", output.problems);
        let line = line_of(&output, 2);
        assert_eq!(line.overrides, vec![p::INCOME_TAX.to_string()]);
        assert_nine(
            line,
            &yi_nine(
                1_760_000, 225_600, 30_000, 255_600, 1_504_400, 7_500, 1_496_900,
            ),
        );
        assert_eq!(output.totals.get(p::INCOME_TAX), Some(&30_000));
        assert_eq!(output.totals.get(p::NET_PAY), Some(&1_496_900));
    }

    #[test]
    fn a_manual_entry_for_a_computed_item_is_ignored() {
        // 被按扣缴端的数改过的 R 走 overrides，不走 manual
        let mut input = period(vec![yi()]);
        input.employees[0]
            .manual
            .push((p::INCOME_TAX.to_string(), Some(99_999)));
        input.employees[0]
            .manual
            .push((p::GROSS_PAY.to_string(), Some(1)));
        let line = computed(&input, 2);
        assert_eq!(line.amounts.get(p::INCOME_TAX), Some(&25_332));
        assert_eq!(line.amounts.get(p::GROSS_PAY), Some(&1_760_000));
        assert!(line.overrides.is_empty());
    }

    #[test]
    fn an_override_does_not_hide_a_broken_tax_context() {
        // 系统数算不出来时，有 overrides 也照样进 problems（系统数照算，只是不采用）
        let mut input = period(vec![yi()]);
        input.employees[0]
            .overrides
            .push((p::INCOME_TAX.to_string(), 30_000));
        input.employees[0].tax.history.months_employed = 12;
        let output = calculate(&input).expect("整月算得出来");
        the_problem(&output, 2);
        let line = line_of(&output, 2);
        assert!(line.amounts.is_empty());
        assert!(line.overrides.is_empty());
        assert_eq!(line.net_cents, None);
    }

    #[test]
    fn union_fee_uses_gross_pay_when_configured() {
        // L9
        let mut input = period(vec![yi()]);
        input.rules = revalue(&input.rules, keys::UNION_BASE, "gross");
        let line = computed(&input, 2);
        assert_nine(
            &line,
            // 17,600.00 × 0.5% = 88.00
            &yi_nine(
                1_760_000, 225_600, 25_332, 250_932, 1_509_068, 8_800, 1_500_268,
            ),
        );
    }

    #[test]
    fn a_manual_earning_outside_gross_can_join_the_union_base() {
        // 驻村补贴不计入应发、计税；再勾"计入工会经费基数"时基数把它加回来，工会经费和实发回到 L1 的数
        let mut input = period(vec![yi()]);
        input.items = with_item(&input.items, p::VILLAGE_ALLOWANCE, |item| {
            item.in_gross = false;
            item.tax_attribute = TaxAttribute::Taxable;
        });
        let unflagged = computed(&input, 2);
        // 基数取 T = 14,590.68 → 14,590.00 × 0.5% = 72.95 → 73.00
        assert_nine(
            &unflagged,
            &Nine {
                fixed_wage: Some(1_200_000),
                advance_performance: Some(540_000),
                gross_pay: 1_710_000,
                social_total: 225_600,
                income_tax: 25_332,
                deduction_total: 250_932,
                after_tax: 1_459_068,
                union_fee: 7_300,
                net_pay: 1_501_768,
            },
        );
        input.items = with_item(&input.items, p::VILLAGE_ALLOWANCE, |item| {
            item.in_union_base = true
        });
        let flagged = computed(&input, 2);
        // 基数 14,590.68 + 500.00 = 15,090.68 → 15,090.00 × 0.5% = 75.45 → 75.00
        assert_nine(
            &flagged,
            &Nine {
                fixed_wage: Some(1_200_000),
                advance_performance: Some(540_000),
                gross_pay: 1_710_000,
                social_total: 225_600,
                income_tax: 25_332,
                deduction_total: 250_932,
                after_tax: 1_459_068,
                union_fee: 7_500,
                net_pay: 1_501_568,
            },
        );
    }

    #[test]
    fn a_manual_deduction_outside_gross_and_social_can_join_the_union_base() {
        // 手工扣款项"其他扣款"200.00：不进应发、不进社保合计，从实发里扣；勾了"计入工会经费基数"时从基数里减
        let mut input = period(vec![jia()]);
        input.items.push(custom_deduction(
            91,
            "custom_misc",
            "其他扣款",
            TaxAttribute::None,
        ));
        input.employees[0]
            .manual
            .push(("custom_misc".to_string(), Some(20_000)));
        let unflagged = computed(&input, 1);
        assert_nine(
            &unflagged,
            &Nine {
                fixed_wage: Some(600_000),
                advance_performance: Some(270_000),
                gross_pay: 870_000,
                social_total: 215_600,
                income_tax: 0,
                deduction_total: 215_600,
                after_tax: 654_400,
                union_fee: 3_300,
                net_pay: 631_100,
            },
        );
        input.items = with_item(&input.items, "custom_misc", |item| {
            item.in_union_base = true
        });
        let flagged = computed(&input, 1);
        // 基数 6,544.00 − 200.00 = 6,344.00 → 6,340.00 × 0.5% = 31.70 → 32.00
        assert_nine(
            &flagged,
            &Nine {
                fixed_wage: Some(600_000),
                advance_performance: Some(270_000),
                gross_pay: 870_000,
                social_total: 215_600,
                income_tax: 0,
                deduction_total: 215_600,
                after_tax: 654_400,
                union_fee: 3_200,
                net_pay: 631_200,
            },
        );
    }

    #[test]
    fn negative_net_pay_is_computed_not_rejected() {
        // L4
        let line = computed(&period(vec![ding()]), 4);
        assert_cents(&line.amounts, &[(p::FIXED_AMOUNT, 150_000)]);
        assert_nine(
            &line,
            &Nine {
                fixed_wage: None,
                advance_performance: None,
                gross_pay: 150_000,
                social_total: 215_600,
                income_tax: 0,
                deduction_total: 215_600,
                after_tax: -65_600,
                // 税后工资为负不收工会经费（使用者 2026-12-26 定"负数时按 0"）
                union_fee: 0,
                net_pay: -65_600,
            },
        );
        assert_eq!(line.net_cents, Some(-65_600));
        // 提醒的文字由服务层拿 NEGATIVE_NET_HINT 生成，这里只提供这一句
        assert!(NEGATIVE_NET_HINT.contains("实发工资为负"));
        assert!(NEGATIVE_NET_HINT.contains("不能封账"));
    }

    #[test]
    fn mid_month_joiner_is_prorated() {
        // L11：甲 2027-03-15 入职，在职 13 个计薪日；没有扣除记录
        let mut jia = jia_no_deduction_record();
        jia.employed = Some((day(2027, 3, 15), day(2027, 3, 31)));
        let line = computed(&period(vec![jia]), 1);
        assert_cents(&line.amounts, &[(p::ANNUAL_SALARY, 18_000_000)]);
        assert_nine(
            &line,
            &Nine {
                // 180,000.00 × 40% × 13 ÷ (12 × 21.75) = 3,586.21
                fixed_wage: Some(358_621),
                // 180,000.00 × 60% × 30% × 13 ÷ (12 × 21.75) = 1,613.79
                advance_performance: Some(161_379),
                gross_pay: 520_000,
                social_total: 215_600,
                // 个税只认领一个月的减除费用，累计应纳税所得额为负
                income_tax: 0,
                deduction_total: 215_600,
                after_tax: 304_400,
                union_fee: 1_500,
                net_pay: 302_900,
            },
        );
    }

    #[test]
    fn calendar_day_proration() {
        // L18：甲按日历天数折算（17/31），没有手工项、没有扣除记录
        let mut input = period(vec![jia_bare()]);
        input.rules = revalue(&input.rules, keys::PRORATION_BASIS, "calendar_days");
        input.employees[0].employed = Some((day(2027, 3, 15), day(2027, 3, 31)));
        let line = computed(&input, 1);
        assert_nine(
            &line,
            &Nine {
                // 180,000.00 × 40% × 17 ÷ (12 × 31) = 3,290.32
                fixed_wage: Some(329_032),
                // 180,000.00 × 60% × 30% × 17 ÷ (12 × 31) = 1,480.65
                advance_performance: Some(148_065),
                gross_pay: 477_097,
                social_total: 0,
                income_tax: 0,
                deduction_total: 0,
                after_tax: 477_097,
                union_fee: 2_400,
                net_pay: 474_697,
            },
        );
    }

    #[test]
    fn leaver_in_the_month_is_prorated() {
        // L19：甲 2027-03-20 离职，在职到 03-19（15 个计薪日）；没有手工项、没有扣除记录
        let mut input = period(vec![jia_bare()]);
        input.employees[0].employed = Some((day(2027, 3, 1), day(2027, 3, 19)));
        let line = computed(&input, 1);
        assert_nine(
            &line,
            &Nine {
                // 180,000.00 × 40% × 15 ÷ (12 × 21.75) = 4,137.93
                fixed_wage: Some(413_793),
                // 180,000.00 × 60% × 30% × 15 ÷ (12 × 21.75) = 1,862.07
                advance_performance: Some(186_207),
                gross_pay: 600_000,
                social_total: 0,
                // (6,000.00 − 5,000.00) × 3%
                income_tax: 3_000,
                deduction_total: 3_000,
                after_tax: 597_000,
                union_fee: 3_000,
                net_pay: 594_000,
            },
        );
    }

    #[test]
    fn manual_item_rounding_applies_to_hpf() {
        // L16a、L16b
        let l1 = computed(&period(vec![yi()]), 2).amounts;
        let mut input = period(vec![yi()]);
        // 1,234.40 → 1,234.00
        input.employees[0].manual = retype(&input.employees[0], p::SOCIAL_HPF, Some(123_440));
        let down = computed(&input, 2);
        assert_cents(&down.amounts, &[(p::SOCIAL_HPF, 123_400)]);
        assert_nine(
            &down,
            &yi_nine(
                1_760_000, 225_500, 25_335, 250_835, 1_509_165, 7_500, 1_501_665,
            ),
        );
        // 1,234.50：恰好一半，进位成 1,235.00，整行和 L1 相同
        input.employees[0].manual = retype(&input.employees[0], p::SOCIAL_HPF, Some(123_450));
        let up = computed(&input, 2);
        assert_cents(&up.amounts, &[(p::SOCIAL_HPF, 123_500)]);
        assert_eq!(up.amounts, l1);
    }

    #[test]
    fn fixed_monthly_amount_is_prorated_for_a_partial_month() {
        // L14：丙当月 15 日起内退。3,000.00 × 13 ÷ 21.75 = 1,793.10
        let mut input = period(vec![bing()]);
        input.employees[0].employed = Some((day(2027, 3, 15), day(2027, 3, 31)));
        let line = computed(&input, 3);
        assert_cents(&line.amounts, &[(p::FIXED_AMOUNT, 179_310)]);
        assert_nine(
            &line,
            &Nine {
                fixed_wage: None,
                advance_performance: None,
                gross_pay: 179_310,
                social_total: 122_100,
                income_tax: 0,
                deduction_total: 122_100,
                after_tax: 57_210,
                union_fee: 300,
                net_pay: 56_910,
            },
        );
    }

    #[test]
    fn second_month_in_the_same_tax_period_pays_the_merged_difference() {
        // L12：乙是同一税款所属期的第二笔
        let mut input = period(vec![yi()]);
        let second = &mut input.employees[0];
        second.tax.history = hist(0, 0, 0, 0, 1);
        second.tax.sibling = Some(NORMAL);
        second.tax.already_withheld_cents = 25_332;
        second.tax.claims_month = false;
        // 本期的 2,000.00 已由第一笔认领，在 sibling 里
        second.tax.extra_deduction_cents = 0;
        let line = computed(&input, 2);
        assert_nine(
            &line,
            // 两笔合并 716.64 − 第一笔 253.32
            &yi_nine(
                1_760_000, 225_600, 46_332, 271_932, 1_488_068, 7_400, 1_480_668,
            ),
        );
    }

    #[test]
    fn later_payment_back_claims_deductions_registered_after_the_first_was_closed() {
        // L12b：扣除记录在第一笔封账之后才登记、起始月落在本期，由第二笔补认领
        let mut input = period(vec![yi()]);
        let second = &mut input.employees[0];
        second.tax.history = hist(0, 0, 0, 0, 1);
        second.tax.sibling = Some(TaxPeriodAmounts {
            income_cents: 1_760_000,
            special_deduction_cents: 215_600,
            extra_deduction_cents: 0,
        });
        second.tax.already_withheld_cents = 31_332;
        second.tax.claims_month = false;
        second.tax.extra_deduction_cents = 200_000;
        let line = computed(&input, 2);
        // 两笔合并 716.64 − 第一笔 313.32
        assert_nine(
            &line,
            &yi_nine(
                1_760_000, 225_600, 40_332, 265_932, 1_494_068, 7_500, 1_486_568,
            ),
        );

        // 它的第一笔：当时没有扣扣除额，累计应纳税所得额 10,444.00 × 3%
        let mut first = yi();
        first.tax.extra_deduction_cents = 0;
        let first = computed(&period(vec![first]), 2);
        assert_eq!(first.amounts.get(p::INCOME_TAX), Some(&31_332));
        // 两笔合计 716.64，和 L12 的两笔合计一样：少扣的在这一期补回来了
        assert_eq!(31_332 + 40_332, 71_664);
        assert_eq!(25_332 + 46_332, 71_664);
    }

    #[test]
    fn a_later_payment_after_an_unpaid_earlier_one_claims_the_full_deduction() {
        // L12c：同一期的前一笔不计发，三项都是 0、没认领过扣除额
        let mut input = period(vec![yi()]);
        let second = &mut input.employees[0];
        second.tax.history = hist(0, 0, 0, 0, 1);
        second.tax.sibling = Some(TaxPeriodAmounts::default());
        second.tax.already_withheld_cents = 0;
        second.tax.claims_month = false;
        second.tax.extra_deduction_cents = 200_000;
        let line = computed(&input, 2);
        // 整行和 L1 相同：本期那一个月已经数在 history.months_employed 里，本笔认领全部 2,000.00
        assert_nine(
            &line,
            &yi_nine(
                1_760_000, 225_600, 25_332, 250_932, 1_509_068, 7_500, 1_501_568,
            ),
        );
    }

    #[test]
    fn opening_balances_flow_into_the_tax() {
        // L13：带期初累计数
        let mut input = period(vec![yi()]);
        input.employees[0].tax.history = hist(10_000_000, 1_200_000, 1_000_000, 120_000, 5);
        let line = computed(&input, 2);
        assert_nine(
            &line,
            // 累计应纳税所得额 61,444.00：10% − 2,520.00 − 已预扣 1,200.00 = 2,424.40
            &yi_nine(
                1_760_000, 225_600, 242_440, 468_040, 1_291_960, 6_500, 1_285_460,
            ),
        );
    }

    #[test]
    fn december_wage_paid_in_january_starts_the_new_tax_year() {
        // 12 月工资次年 1 月发放：规则从 2026-01 起生效，history 全零
        let mut input = period(vec![yi()]);
        input.month = pay(2026, 12);
        input.tax_period = tax(2027, 1);
        input.rules = reference_rules(ym(2026, 1));
        let line = computed(&input, 2);
        // 新一年的第一个税款所属期只扣一个月的减除费用，和 L1 一模一样，不带上一年 12 月的累计
        assert_nine(
            &line,
            &yi_nine(
                1_760_000, 225_600, 25_332, 250_932, 1_509_068, 7_500, 1_501_568,
            ),
        );
    }

    #[test]
    fn the_second_payment_in_the_first_tax_period_of_a_year_is_not_a_carried_over_history() {
        // 同一税款所属期的第二笔落在 1 月（本纳税年度的第一期）：前一笔那一个月已经由服务层数进 history.months_employed
        // （领域分册 3.1 第 5 条），四项累计金额仍是 0。这不是"带着上一年的累计"，不能被第 7.4 步的防呆拦住——
        // 12 月工资次年 1 月发放、同在 1 月还有另一份工资表时就是这种输入。依次是 L12、L12c，整行应等于税款所属期在 4 月时算出的那一行
        let cases = [
            // L12：前一笔计发，认领了本期的 2,000.00
            (
                NORMAL,
                25_332,
                0,
                yi_nine(
                    1_760_000, 225_600, 46_332, 271_932, 1_488_068, 7_400, 1_480_668,
                ),
            ),
            // L12c：前一笔不计发，三项都是 0，本笔认领全部 2,000.00，整行等于 L1
            (
                TaxPeriodAmounts::default(),
                0,
                200_000,
                yi_nine(
                    1_760_000, 225_600, 25_332, 250_932, 1_509_068, 7_500, 1_501_568,
                ),
            ),
        ];
        for (sibling, already_withheld, extra_deduction, expected) in cases {
            let mut input = period(vec![yi()]);
            let second = &mut input.employees[0];
            second.tax.history = hist(0, 0, 0, 0, 1);
            second.tax.sibling = Some(sibling);
            second.tax.already_withheld_cents = already_withheld;
            second.tax.claims_month = false;
            second.tax.extra_deduction_cents = extra_deduction;
            let april = computed(&input, 2);
            assert_nine(&april, &expected);
            // 同一份输入原样换成 12 月工资、次年 1 月发放（规则从 2026-01 起生效）
            input.month = pay(2026, 12);
            input.tax_period = tax(2027, 1);
            input.rules = reference_rules(ym(2026, 1));
            let january = computed(&input, 2);
            assert_eq!(january, april, "整行应等于税款所属期在 4 月时的那一行");
        }
    }

    // ---------- 不计发的人、一个人的问题 ----------

    #[test]
    fn not_included_employee_is_skipped_and_excluded_from_totals() {
        let input = period(vec![ji(), yi()]);
        let output = calculate(&input).expect("整月算得出来");
        assert!(output.problems.is_empty(), "{:?}", output.problems);
        // 行的顺序和输入一样
        assert_eq!(output.lines.len(), 2);
        assert_eq!(output.lines[0].employee_id, EmployeeId(6));
        assert_eq!(output.lines[1].employee_id, EmployeeId(2));
        let line = line_of(&output, 6);
        assert!(!line.included);
        assert!(line.amounts.is_empty());
        assert!(line.overrides.is_empty());
        assert_eq!(line.net_cents, None);
        // 文字原样带回；手工项不参与计算
        assert_eq!(
            line.texts.get(p::REMARK).map(String::as_str),
            Some("本月停发")
        );
        // 三项都是 0
        let amounts = tax_amounts(&input.items, &[], &line.amounts).expect("三项算得出来");
        assert_eq!(amounts, TaxPeriodAmounts::default());
        // 不进合计：合计等于只有乙一个人的合计
        let alone = calculate(&period(vec![yi()])).expect("乙算得出来");
        assert_eq!(output.totals, alone.totals);
        assert_eq!(output.totals, line_of(&alone, 2).amounts);
        assert_nine(
            line_of(&output, 2),
            &yi_nine(
                1_760_000, 225_600, 25_332, 250_932, 1_509_068, 7_500, 1_501_568,
            ),
        );

        // 第 1 步就跳过了，"没有认领本期"的防呆轮不到他（他的 tax 本来就该装配成零，但坏数据也不该拦住别人）
        let mut input = period(vec![ji(), yi()]);
        input.employees[0].tax.claims_month = false;
        input.employees[0].tax.history = hist(1, 1, 1, 1, 12);
        input.employees[0].standard = None;
        let output = calculate(&input).expect("整月算得出来");
        assert!(output.problems.is_empty(), "{:?}", output.problems);
        assert_eq!(line_of(&output, 2).net_cents, Some(1_501_568));
    }

    #[test]
    fn employee_without_standard_goes_to_problems_and_others_still_compute() {
        let output = calculate(&period(vec![wu(), yi()])).expect("整月算得出来");
        let problem = the_problem(&output, 5);
        assert_eq!(problem.error.field, Some("standard"));
        assert!(
            problem.error.message.contains("没有现行有效的薪酬标准"),
            "{}",
            problem.error.message
        );
        // 出错的行：included 照输入，金额和改过的计算项为空，实发为空
        let line = line_of(&output, 5);
        assert!(line.included);
        assert!(line.amounts.is_empty());
        assert!(line.overrides.is_empty());
        assert_eq!(line.net_cents, None);
        // 算不出来的人三项都是 0
        let amounts = tax_amounts(&items(), &[], &line.amounts).expect("三项算得出来");
        assert_eq!(amounts, TaxPeriodAmounts::default());
        // 别人照算；合计也等于只有乙一个人的合计
        assert_nine(
            line_of(&output, 2),
            &yi_nine(
                1_760_000, 225_600, 25_332, 250_932, 1_509_068, 7_500, 1_501_568,
            ),
        );
        let alone = calculate(&period(vec![yi()])).expect("乙算得出来");
        assert_eq!(output.totals, alone.totals);
    }

    #[test]
    fn negative_manual_deduction_is_a_problem() {
        let mut input = period(vec![yi()]);
        input.employees[0].manual =
            retype(&input.employees[0], p::ATTENDANCE_DEDUCTION, Some(-100));
        let output = calculate(&input).expect("整月算得出来");
        let problem = the_problem(&output, 2);
        assert_eq!(problem.error.field, Some(p::ATTENDANCE_DEDUCTION));
        assert!(
            problem.error.message.contains("请填正数"),
            "{}",
            problem.error.message
        );
        assert_eq!(line_of(&output, 2).net_cents, None);
    }

    #[test]
    fn negative_manual_earning_is_a_problem() {
        let mut input = period(vec![yi()]);
        input.employees[0].manual = retype(&input.employees[0], p::VILLAGE_ALLOWANCE, Some(-100));
        let output = calculate(&input).expect("整月算得出来");
        let problem = the_problem(&output, 2);
        assert_eq!(problem.error.field, Some(p::VILLAGE_ALLOWANCE));
        assert!(
            problem.error.message.contains("要扣钱请用扣款项"),
            "{}",
            problem.error.message
        );
    }

    #[test]
    fn a_negative_custom_manual_item_is_a_problem() {
        // 使用者后来加的项目：编码不是常量，field 退回到 custom_item，名称写在文字里
        let mut input = period(vec![yi()]);
        input.items.push(custom_deduction(
            91,
            "custom_misc",
            "其他扣款",
            TaxAttribute::None,
        ));
        input.employees[0]
            .manual
            .push(("custom_misc".to_string(), Some(-1)));
        let output = calculate(&input).expect("整月算得出来");
        let problem = the_problem(&output, 2);
        assert_eq!(problem.error.field, Some("custom_item"));
        assert!(
            problem.error.message.contains("其他扣款"),
            "{}",
            problem.error.message
        );
        assert!(
            problem.error.message.contains("请填正数"),
            "{}",
            problem.error.message
        );
    }

    #[test]
    fn separate_tax_method_is_not_supported_yet() {
        let mut input = period(vec![yi()]);
        input.employees[0].adjustments = vec![adj(61, 1_000_000, TaxMethod::Separate)];
        let output = calculate(&input).expect("整月算得出来");
        let problem = the_problem(&output, 2);
        assert_eq!(problem.error.field, Some("adjustment"));
        assert!(
            problem.error.message.contains("单独计税"),
            "{}",
            problem.error.message
        );
    }

    #[test]
    fn tax_difference_must_be_untaxed_and_outside_gross_and_union_base() {
        let refund = || {
            patched(adj(51, 50_000, TaxMethod::None), |a| {
                a.kind = AdjustmentKind::TaxDifference;
                a.category = Some(NoTaxCategory::RefundTax);
            })
        };
        let merged = AdjustmentInput {
            tax_method: TaxMethod::Merged,
            category: None,
            ..refund()
        };
        let in_gross = patched(refund(), |a| a.in_gross = true);
        let in_union_base = patched(refund(), |a| a.in_union_base = true);
        for bad in [merged, in_gross, in_union_base] {
            let mut input = period(vec![yi()]);
            input.employees[0].adjustments = vec![bad];
            let output = calculate(&input).expect("整月算得出来");
            let problem = the_problem(&output, 2);
            assert_eq!(problem.error.field, Some("adjustment"));
            assert!(
                problem.error.message.contains("税款差额只能是不计税"),
                "{}",
                problem.error.message
            );
        }
    }

    #[test]
    fn untaxed_adjustment_cannot_be_in_gross_or_union_base() {
        let in_gross = patched(adj(71, 500_000, TaxMethod::None), |a| a.in_gross = true);
        let in_union_base = patched(adj(72, 500_000, TaxMethod::None), |a| {
            a.in_union_base = true
        });
        for bad in [in_gross, in_union_base] {
            let mut input = period(vec![yi()]);
            input.employees[0].adjustments = vec![bad];
            let output = calculate(&input).expect("整月算得出来");
            let problem = the_problem(&output, 2);
            assert_eq!(problem.error.field, Some("adjustment"));
            assert!(
                problem.error.message.contains("不计税的发放不能勾"),
                "{}",
                problem.error.message
            );
        }
    }

    #[test]
    fn untaxed_adjustment_needs_a_category() {
        let mut input = period(vec![yi()]);
        input.employees[0].adjustments = vec![patched(adj(81, 500_000, TaxMethod::None), |a| {
            a.category = None
        })];
        let output = calculate(&input).expect("整月算得出来");
        let problem = the_problem(&output, 2);
        assert_eq!(problem.error.field, Some("adjustment"));
        assert!(
            problem.error.message.contains("要选一个名目"),
            "{}",
            problem.error.message
        );
    }

    #[test]
    fn first_tax_period_of_year_must_not_carry_history() {
        // 12 月工资次年 1 月发放（本纳税年度的第一期）的那一份输入；不认领本期的，同期要有前一笔
        let january = |claims_month: bool| {
            let mut input = period(vec![yi()]);
            input.month = pay(2026, 12);
            input.tax_period = tax(2027, 1);
            input.rules = reference_rules(ym(2026, 1));
            input.employees[0].tax.claims_month = claims_month;
            input.employees[0].tax.sibling = (!claims_month).then_some(TaxPeriodAmounts::default());
            input
        };
        // 依次是：认领本期？、history。前四行是四项累计金额各带着上一年的数；后三行是月份数不对——
        // 认领本期的这一笔之前本期不该有别的笔，必须是 0；不认领时同期前一笔只有一个月，0 是漏了、2 是多算了
        let carried_over = [
            (true, hist(200_000_000, 0, 0, 0, 12)),
            (true, hist(0, 1, 0, 0, 0)),
            (true, hist(0, 0, 1, 0, 0)),
            (true, hist(0, 0, 0, 1, 0)),
            (true, hist(0, 0, 0, 0, 1)),
            (false, hist(0, 0, 0, 0, 0)),
            (false, hist(0, 0, 0, 0, 2)),
        ];
        for (claims_month, history) in carried_over {
            let mut input = january(claims_month);
            input.employees[0].tax.history = history;
            let output = calculate(&input).expect("整月算得出来");
            let problem = the_problem(&output, 2);
            assert_eq!(problem.error.field, Some("tax"));
            assert!(
                problem.error.message.contains("第一期")
                    && problem.error.message.contains("从零起算"),
                "{}",
                problem.error.message
            );
            assert_eq!(line_of(&output, 2).net_cents, None);
        }
        // 月份数合规的两份都算得出来：认领本期、月份数 0；不认领、月份数恰好 1（见
        // december_wage_paid_in_january_starts_the_new_tax_year 和 the_second_payment_in_the_first_tax_period_…）
        for (claims_month, months) in [(true, 0), (false, 1)] {
            let mut input = january(claims_month);
            input.employees[0].tax.history = hist(0, 0, 0, 0, months);
            let output = calculate(&input).expect("整月算得出来");
            assert!(
                output.problems.is_empty(),
                "{claims_month}、{months}：{:?}",
                output.problems
            );
        }
    }

    #[test]
    fn claiming_no_month_requires_a_sibling() {
        let mut input = period(vec![yi()]);
        input.employees[0].tax.claims_month = false;
        let output = calculate(&input).expect("整月算得出来");
        let problem = the_problem(&output, 2);
        assert_eq!(problem.error.field, Some("tax"));
        assert!(
            problem.error.message.contains("没有认领"),
            "{}",
            problem.error.message
        );
    }

    #[test]
    fn thirteenth_month_is_a_problem() {
        let mut input = period(vec![yi()]);
        input.employees[0].tax.history.months_employed = 12;
        let output = calculate(&input).expect("整月算得出来");
        let problem = the_problem(&output, 2);
        assert_eq!(problem.error.field, Some("tax"));
        assert!(
            problem.error.message.contains("超过 12"),
            "{}",
            problem.error.message
        );
    }

    #[test]
    fn reversed_employment_dates_are_a_problem() {
        let mut input = period(vec![yi()]);
        input.employees[0].employed = Some((day(2027, 3, 20), day(2027, 3, 15)));
        let output = calculate(&input).expect("整月算得出来");
        let problem = the_problem(&output, 2);
        assert_eq!(problem.error.field, Some("employed"));
        assert_eq!(line_of(&output, 2).net_cents, None);
    }

    #[test]
    fn inactive_manual_item_is_ignored() {
        // 把考勤扣款这个项目停用，乙的 manual 里仍有 30,000：不进问题，也不进金额
        let mut input = period(vec![yi()]);
        input.items = with_item(&input.items, p::ATTENDANCE_DEDUCTION, |item| {
            item.status = ItemStatus::Inactive
        });
        let output = calculate(&input).expect("整月算得出来");
        assert!(output.problems.is_empty(), "{:?}", output.problems);
        let line = line_of(&output, 2);
        assert_absent(&line.amounts, &[p::ATTENDANCE_DEDUCTION]);
        assert_nine(
            line,
            &yi_nine(
                1_790_000, 225_600, 26_232, 251_832, 1_538_168, 7_700, 1_530_468,
            ),
        );
        assert_absent(&output.totals, &[p::ATTENDANCE_DEDUCTION]);
    }

    #[test]
    fn texts_carry_only_enabled_text_items() {
        let mut input = period(vec![yi()]);
        // 备注这个项目停用；再给一个不是文字项的编码
        input.items = with_item(&input.items, p::REMARK, |item| {
            item.status = ItemStatus::Inactive
        });
        input.employees[0]
            .texts
            .push((p::FIXED_WAGE.to_string(), "不是文字项".to_string()));
        let line = computed(&input, 2);
        assert!(line.texts.is_empty(), "{:?}", line.texts);
        assert_nine(
            &line,
            &yi_nine(
                1_760_000, 225_600, 25_332, 250_932, 1_509_068, 7_500, 1_501_568,
            ),
        );
    }

    // ---------- 整月的检查、合计、确定性、序列化 ----------

    #[test]
    fn duplicate_item_codes_are_a_month_level_error() {
        let mut input = period(vec![yi()]);
        let mut extra = items().remove(10);
        extra.id = PayItemId(99);
        extra.name = "另一个应发工资".to_string();
        input.items.push(extra);
        assert_eq!(input.items[10].code, p::GROSS_PAY);
        let error = calculate(&input).expect_err("编码重复是整月的错");
        assert_eq!(error.field, Some("items"));
        assert!(error.message.contains(p::GROSS_PAY), "{}", error.message);
    }

    #[test]
    fn two_active_items_in_one_formula_slot_are_a_month_level_error() {
        let mut input = period(vec![yi()]);
        let mut twin = PayItem {
            id: PayItemId(98),
            code: "custom_total".to_string(),
            name: "自定义合计".to_string(),
            formula: Some(PayFormula::NetPay),
            builtin: false,
            ..items().remove(23)
        };
        input.items.push(twin.clone());
        let error = calculate(&input).expect_err("同一个公式槽有两个启用的项目是整月的错");
        assert_eq!(error.field, Some("items"));
        assert!(error.message.contains("实发工资"), "{}", error.message);
        // 停用的那个不占公式槽
        twin.status = ItemStatus::Inactive;
        input.items.pop();
        input.items.push(twin);
        let output = calculate(&input).expect("停用的不算");
        assert!(output.problems.is_empty(), "{:?}", output.problems);
        assert_nine(
            line_of(&output, 2),
            &yi_nine(
                1_760_000, 225_600, 25_332, 250_932, 1_509_068, 7_500, 1_501_568,
            ),
        );
    }

    #[test]
    fn missing_formula_item_is_a_month_level_error() {
        let mut input = period(vec![yi()]);
        input.items.retain(|item| item.code != p::GROSS_PAY);
        let error = calculate(&input).expect_err("缺公式槽是整月的错");
        assert_eq!(error.field, Some("items"));
        assert!(error.message.contains("应发工资"), "{}", error.message);
    }

    #[test]
    fn duplicate_employee_is_a_month_level_error() {
        let error = calculate(&period(vec![yi(), yi()])).expect_err("同一个人出现两次是整月的错");
        assert_eq!(error.field, Some("members"));
        assert!(error.message.contains("T0002"), "{}", error.message);
    }

    #[test]
    fn missing_rule_is_a_month_level_error() {
        let mut input = period(vec![yi()]);
        input.rules = vec![rule(1, keys::FIXED_RATIO, ym(2027, 1), "0.40")];
        let error = calculate(&input).expect_err("缺参数是整月的错");
        assert_eq!(error.field, Some("pay.performance_ratio"));
        assert!(
            error.message.contains("还没有设置「绩效比例」"),
            "{}",
            error.message
        );
    }

    #[test]
    fn totals_sum_only_included_lines_that_computed() {
        let first = calculate(&period(vec![yi(), bing(), ding()])).expect("算得出来");
        assert_cents(
            &first.totals,
            &[
                (p::GROSS_PAY, 2_210_000),
                (p::SOCIAL_TOTAL, 563_300),
                (p::INCOME_TAX, 25_332),
                (p::DEDUCTION_TOTAL, 588_632),
                (p::AFTER_TAX, 1_621_368),
                (p::UNION_FEE, 8_400),
                (p::NET_PAY, 1_612_968),
            ],
        );
        let second = calculate(&period(vec![yi(), jia(), bing()])).expect("算得出来");
        assert_cents(
            &second.totals,
            &[
                (p::FIXED_WAGE, 1_800_000),
                (p::ADVANCE_PERFORMANCE, 810_000),
                (p::FIXED_AMOUNT, 300_000),
                (p::GROSS_PAY, 2_930_000),
                (p::SOCIAL_TOTAL, 563_300),
                (p::INCOME_TAX, 25_332),
                (p::AFTER_TAX, 2_341_368),
                (p::UNION_FEE, 11_700),
                (p::NET_PAY, 2_329_668),
            ],
        );
        // 出错的行和不计发的人不进合计
        let third = calculate(&period(vec![wu(), ji(), yi(), bing(), ding()])).expect("算得出来");
        assert_eq!(third.problems.len(), 1);
        assert_eq!(third.totals, first.totals);
    }

    #[test]
    fn same_input_gives_the_same_output() {
        let input = period(vec![yi(), jia(), bing(), ding(), ji(), wu()]);
        let first = calculate(&input).expect("整月算得出来");
        let second = calculate(&input).expect("整月算得出来");
        assert_eq!(first, second);
        // 行的顺序和输入一样，一一对应
        let order: Vec<EmployeeId> = first.lines.iter().map(|line| line.employee_id).collect();
        let wanted: Vec<EmployeeId> = input
            .employees
            .iter()
            .map(|employee| employee.employee_id)
            .collect();
        assert_eq!(order, wanted);
        assert_eq!(order.len(), 6);
        // 戊算不出来只有他一个人，别人照算
        assert_eq!(first.problems.len(), 1);
        assert_eq!(first.problems[0].employee_id, EmployeeId(5));
        assert_eq!(problem_of(&first, 6), None);
        assert_eq!(line_of(&first, 4).net_cents, Some(-65_600));
        assert_eq!(line_of(&first, 3).net_cents, Some(177_000));
        assert_eq!(line_of(&first, 1).net_cents, Some(651_100));
    }

    #[test]
    fn period_input_round_trips_through_json() {
        // WP8 的快照靠它：每个字段都能序列化，日期、年月是文本，金额是整数
        let mut input = period(vec![yi(), ji()]);
        let yi = &mut input.employees[0];
        yi.employed = Some((day(2027, 3, 15), day(2027, 3, 31)));
        yi.adjustments.push(back_pay());
        yi.overrides.push((p::INCOME_TAX.to_string(), 30_000));
        yi.tax.agent_tax_cents = Some(30_000);
        yi.tax.sibling = Some(NORMAL);
        let value = serde_json::to_value(&input).expect("编码得出");
        assert_eq!(value["month"], json!("2027-03"));
        assert_eq!(value["tax_period"], json!("2027-04"));
        assert_eq!(
            value["employees"][0]["employed"],
            json!(["2027-03-15", "2027-03-31"])
        );
        assert_eq!(value["employees"][1]["employed"], json!(null));
        assert_eq!(
            value["employees"][0]["standard"]["effective_from"],
            json!("2027-01")
        );
        assert_eq!(
            value["employees"][0]["standard"]["amount_cents"],
            json!(36_000_000)
        );
        assert_eq!(value["employees"][0]["member_id"], json!(2));
        assert_eq!(
            value["employees"][0]["manual"][0],
            json!(["attendance_deduction", 30000])
        );
        assert_eq!(
            value["employees"][0]["overrides"],
            json!([["income_tax", 30000]])
        );
        assert_eq!(
            value["employees"][0]["tax"]["agent_tax_cents"],
            json!(30000)
        );
        assert_eq!(
            value["employees"][0]["tax"]["sibling"]["income_cents"],
            json!(1_760_000)
        );
        assert_eq!(
            value["employees"][0]["adjustments"][0],
            json!({"id":31,"kind":"back_pay","amount_cents":1000000,"tax_method":"merged","category":null,"in_gross":false,"in_union_base":false})
        );
        assert_eq!(
            value["rules"][0],
            json!({"id":1,"rule_key":"pay.fixed_ratio","effective_from":"2027-01","value_text":"0.40","note":"","voided":false})
        );
        let text = serde_json::to_string(&input).expect("编码得出");
        assert_eq!(
            serde_json::from_str::<PeriodInput>(&text).expect("解码得出"),
            input
        );

        // 后来加的 overrides、可空的 employed 和 agent_tax_cents 缺了也能解回来（缺的就是空）
        let mut trimmed = value.clone();
        let yi = trimmed["employees"][0].as_object_mut().expect("是对象");
        yi.remove("overrides");
        yi.remove("employed");
        yi.get_mut("tax")
            .expect("有 tax")
            .as_object_mut()
            .expect("是对象")
            .remove("agent_tax_cents");
        let decoded: PeriodInput = serde_json::from_value(trimmed).expect("解码得出");
        let mut expected = input.clone();
        let yi = &mut expected.employees[0];
        yi.overrides.clear();
        yi.employed = None;
        yi.tax.agent_tax_cents = None;
        assert_eq!(decoded, expected);

        // 一行结果也能编解码（封账时存 result_json 用）
        let line = computed(&input, 2);
        let text = serde_json::to_string(&line).expect("编码得出");
        assert_eq!(
            serde_json::from_str::<PayLineResult>(&text).expect("解码得出"),
            line
        );
    }

    // ---------- 第 4.5 步：社保个人部分（二期第 2 步） ----------

    /// 启用了社保自动计算的预置项目：K/M/O/大病/P 五项带上各自的公式槽（source 是 formula）。
    fn items_social_enabled() -> Vec<PayItem> {
        let items = with_item(&items(), p::SOCIAL_PENSION, |item| {
            item.source = PaySource::Formula;
            item.formula = Some(PayFormula::SocialPension);
        });
        let items = with_item(&items, p::SOCIAL_UNEMPLOYMENT, |item| {
            item.source = PaySource::Formula;
            item.formula = Some(PayFormula::SocialUnemployment);
        });
        let items = with_item(&items, p::SOCIAL_MEDICAL, |item| {
            item.source = PaySource::Formula;
            item.formula = Some(PayFormula::SocialMedical);
        });
        let items = with_item(&items, p::SOCIAL_CRITICAL_ILLNESS, |item| {
            item.source = PaySource::Formula;
            item.formula = Some(PayFormula::SocialCriticalIllness);
        });
        with_item(&items, p::SOCIAL_HPF, |item| {
            item.source = PaySource::Formula;
            item.formula = Some(PayFormula::SocialHpf);
        })
    }

    /// 带社保参数的规则：参考值那一套（公积金比例的参考值留空，按 5% 填），从 `from` 起生效。
    fn rules_with_social(from: YearMonth) -> Vec<PayRule> {
        revalue(&reference_rules(from), keys::RATE_HPF, r#"{"rate":"0.05"}"#)
    }

    /// 去掉全部社保键的版本（没启用自动计算的库长这样）。
    fn rules_without_social(from: YearMonth) -> Vec<PayRule> {
        reference_rules(from)
            .into_iter()
            .filter(|rule| !rule.rule_key.starts_with(keys::SOCIAL_PREFIX))
            .collect()
    }

    /// 一条参保与基数。
    fn entry(kind: &str, status: &str, base_cents: Option<i64>) -> SocialContribution {
        SocialContribution {
            kind: kind.to_string(),
            status: status.to_string(),
            base_cents,
        }
    }

    /// 甲的参保与基数：四个险种都是本单位缴，基数同一个数。
    fn own_all(base_cents: i64) -> Vec<SocialContribution> {
        vec![
            entry("pension", "own", Some(base_cents)),
            entry("unemployment", "own", Some(base_cents)),
            entry("medical", "own", Some(base_cents)),
            entry("hpf", "own", Some(base_cents)),
        ]
    }

    /// 启用社保的月份。
    fn social_period(employees: Vec<EmployeePayInput>, rules: Vec<PayRule>) -> PeriodInput {
        PeriodInput {
            month: pay(2027, 3),
            tax_period: tax(2027, 4),
            items: items_social_enabled(),
            rules,
            employees,
        }
    }

    /// 甲整月算完：五个槽按基数和比例（基数正好是下限 4,403.00）、Q 加上五个槽、
    /// 五个槽按计税属性进累计专项扣除（R 因此按这套数算）。
    #[test]
    fn social_slots_compute_from_the_base_and_rates() {
        let mut jia = jia();
        jia.manual.clear();
        jia.social = own_all(440_300);
        let input = social_period(vec![jia], rules_with_social(ym(2027, 1)));
        let output = calculate(&input).expect("算得出来");
        assert!(output.problems.is_empty(), "{:?}", output.problems);
        let line = line_of(&output, 1);
        assert_cents(
            &line.amounts,
            &[
                (p::SOCIAL_PENSION, 35_224),       // 4,403.00 × 8% = 352.24
                (p::SOCIAL_UNEMPLOYMENT, 1_321), // 4,403.00 × 0.3% = 13.209 → 13.21（到分，五也进位）
                (p::SOCIAL_MEDICAL, 8_806),      // 4,403.00 × 2%
                (p::SOCIAL_CRITICAL_ILLNESS, 100), // 大病固定 1.00 元，不乘基数
                (p::SOCIAL_HPF, 22_000),         // 4,403.00 × 5% = 220.15 → 到元、四舍五入 220.00
                (p::SOCIAL_TOTAL, 67_451),       // Q = 五项之和（甲没有 L/N）
            ],
        );
        // J = 8,700.00；R：累计应税 = 8,700.00 − 674.51（专项扣除含五个槽）− 2,000.00（专项附加）
        // − 5,000.00（减除费用）= 1,025.49 × 3% = 30.76；S = 705.27、T = 7,994.73；
        // U：7,994.73 → 7,990.00 → 39.95 → 40.00；V = 7,954.73
        assert_cents(
            &line.amounts,
            &[
                (p::GROSS_PAY, 870_000),
                (p::INCOME_TAX, 3_076),
                (p::DEDUCTION_TOTAL, 70_527),
                (p::AFTER_TAX, 799_473),
                (p::UNION_FEE, 4_000),
            ],
        );
        assert_eq!(line.net_cents, Some(795_473));
        assert!(line.overrides.is_empty());
        // "一笔工资进个税的三项"同一个定义：五个槽全部进专项扣除
        let amounts = &line.amounts;
        let current = tax_amounts(&input.items, &[], amounts).expect("三项算得出来");
        assert_eq!(current.special_deduction_cents, 67_451);
        assert_eq!(current.income_cents, 870_000);
        assert_eq!(current.extra_deduction_cents, 0);
    }

    /// 基数高于上限按上限算（0.2 第 1 条；年薪 480,000 的人月约 40,000，天然是这种例子）。
    #[test]
    fn a_base_above_the_upper_bound_is_clamped() {
        let mut jia = jia();
        jia.manual.clear();
        jia.social = own_all(4_000_000);
        let output =
            calculate(&social_period(vec![jia], rules_with_social(ym(2027, 1)))).expect("算得出来");
        let line = line_of(&output, 1);
        assert_cents(
            &line.amounts,
            &[
                (p::SOCIAL_PENSION, 176_136), // 社保上限 22,017.00 × 8% = 1,761.36
                // 公积金用自己那套上下限：4,403.00 的下限之外是上限 32,543.00 × 5% = 1,627.15 → 到元 1,627.00
                (p::SOCIAL_HPF, 162_700),
            ],
        );
    }

    /// 参保状态：other_unit 的险种本单位不出数（K/P 空着）、none 同样不出数；
    /// L/N 仍是手工项、照旧进 Q（答复③、0.2 第 7 条）。
    #[test]
    fn other_unit_and_none_kinds_pay_nothing_but_l_n_stay_manual() {
        let mut bu = employee(2, "T0002", "卜十四", PayMethod::Annual, 36_000_000);
        bu.manual = vec![
            (p::SOCIAL_PENSION_OTHER.to_string(), Some(10_000)),
            (p::SOCIAL_UNEMPLOYMENT_OTHER.to_string(), Some(20_000)),
        ];
        bu.social = vec![
            entry("pension", "other_unit", None),
            entry("unemployment", "own", Some(440_300)),
            entry("medical", "own", Some(440_300)),
            entry("hpf", "none", None),
        ];
        let output =
            calculate(&social_period(vec![bu], rules_with_social(ym(2027, 1)))).expect("算得出来");
        assert!(output.problems.is_empty(), "{:?}", output.problems);
        let line = line_of(&output, 2);
        // K、P 不出数；Q = M 13.21 + O 88.06 + 大病 1.00 + L 100.00 + N 200.00 = 402.27
        assert_absent(&line.amounts, &[p::SOCIAL_PENSION, p::SOCIAL_HPF]);
        assert_cents(&line.amounts, &[(p::SOCIAL_TOTAL, 40_227)]);
        // 实发是整条链算出来的（发薪、个税、工会经费都按 Q 走），这里不逐格重复；Q 对了链条就对
        assert!(line.net_cents.is_some());
    }

    /// 本单位缴但没有基数：这个人算不出来（漏扣比多扣难查，不按 0——0.2 第 11 条），别人照算。
    #[test]
    fn own_without_a_base_is_a_problem() {
        let mut jia = jia();
        jia.manual.clear();
        jia.social = vec![
            entry("pension", "own", None),
            entry("unemployment", "own", Some(440_300)),
            entry("medical", "own", Some(440_300)),
            entry("hpf", "own", Some(440_300)),
        ];
        let mut bing = bing();
        bing.manual.clear();
        bing.social = own_all(440_300);
        let output = calculate(&social_period(
            vec![jia, bing],
            rules_with_social(ym(2027, 1)),
        ))
        .expect("别人照算");
        let problem = the_problem(&output, 1);
        assert_eq!(problem.error.field, Some(p::SOCIAL_PENSION));
        assert!(
            problem.error.message.contains("缴费基数")
                && problem.error.message.contains("缴费基数"),
            "{}",
            problem.error.message
        );
        assert!(
            problem.error.message.contains("某甲"),
            "问题里说清是谁：{}",
            problem.error.message
        );
        assert!(
            line_of(&output, 1).amounts.is_empty(),
            "算不出来的人金额为空"
        );
        assert!(line_of(&output, 3).net_cents.is_some(), "丙照算");
    }

    /// 没有参保信息的险种也算不出来（启用之前先录参保——启用确认框说明的三件事之一）。
    #[test]
    fn a_kind_without_an_enrollment_row_is_a_problem() {
        let mut jia = jia();
        jia.manual.clear();
        jia.social = Vec::new();
        let output =
            calculate(&social_period(vec![jia], rules_with_social(ym(2027, 1)))).expect("算得出来");
        let problem = the_problem(&output, 1);
        assert!(
            problem.error.message.contains("参保信息"),
            "{}",
            problem.error.message
        );
    }

    /// 社保参数一个版本都没有、五个槽又有启用项目：每个计发的人一条问题（缺参数可以之后补、补完重算），
    /// 文字指向缴费参数页。
    #[test]
    fn enabled_slots_without_params_put_everyone_into_problems() {
        let mut jia = jia();
        jia.manual.clear();
        jia.social = own_all(440_300);
        let ji = ji();
        let output = calculate(&social_period(
            vec![jia, ji],
            rules_without_social(ym(2027, 1)),
        ))
        .expect("整月不报错");
        assert_eq!(
            output.problems.len(),
            1,
            "只有计发的甲进问题：{:?}",
            output.problems
        );
        let problem = &output.problems[0];
        assert_eq!(problem.employee_id, EmployeeId(1));
        assert!(
            problem.error.message.contains("缴费参数"),
            "{}",
            problem.error.message
        );
    }

    /// 月中入职 / 离职不折算（0.2 第 10 条）：发薪项按折算系数走，社保按整月。
    #[test]
    fn social_is_not_prorated_for_a_partial_month() {
        let mut jia = jia();
        jia.manual.clear();
        jia.employed = Some((day(2027, 3, 15), day(2027, 3, 31)));
        jia.social = own_all(440_300);
        let output =
            calculate(&social_period(vec![jia], rules_with_social(ym(2027, 1)))).expect("算得出来");
        let line = line_of(&output, 1);
        // 社保和整月一模一样，不乘折算系数
        assert_cents(
            &line.amounts,
            &[(p::SOCIAL_PENSION, 35_224), (p::SOCIAL_TOTAL, 67_451)],
        );
    }

    /// 覆盖：某槽"改为手工数"之后生效数用覆盖值，Q 和个税都跟着走，行里带着"改过"的记号；
    /// 手工项通道里的同一个编码被忽略（项目已是公式项）。
    #[test]
    fn an_override_on_a_social_slot_feeds_q_and_the_result() {
        let mut jia = jia();
        jia.manual.clear();
        jia.manual = vec![(p::SOCIAL_HPF.to_string(), Some(1))]; // 公式项的手工数：忽略
        jia.overrides = vec![(p::SOCIAL_HPF.to_string(), 50_000)];
        jia.social = own_all(440_300);
        let output =
            calculate(&social_period(vec![jia], rules_with_social(ym(2027, 1)))).expect("算得出来");
        let line = line_of(&output, 1);
        assert_cents(
            &line.amounts,
            &[
                (p::SOCIAL_HPF, 50_000),
                // Q = 352.24 + 13.21 + 88.06 + 1.00 + 500.00（覆盖值，不是算出的 220.00）
                (p::SOCIAL_TOTAL, 95_451),
            ],
        );
        assert_eq!(line.overrides, vec![p::SOCIAL_HPF.to_string()]);
    }

    /// 大病医疗的参保状态随医疗保险：医保是"其他单位缴 / 不缴"时，大病槽也不出数。
    #[test]
    fn critical_illness_follows_the_medical_enrollment() {
        let mut jia = jia();
        jia.manual.clear();
        let mut social = own_all(440_300);
        let medical = social
            .iter_mut()
            .find(|entry| entry.kind == "medical")
            .expect("有医疗");
        medical.status = "other_unit".to_string();
        medical.base_cents = None;
        jia.social = social;
        let output =
            calculate(&social_period(vec![jia], rules_with_social(ym(2027, 1)))).expect("算得出来");
        let line = line_of(&output, 1);
        assert_absent(
            &line.amounts,
            &[p::SOCIAL_MEDICAL, p::SOCIAL_CRITICAL_ILLNESS],
        );
        // Q = 352.24 + 13.21 + 220.00（医保和大病都不出数）
        assert_cents(&line.amounts, &[(p::SOCIAL_TOTAL, 58_545)]);
    }

    /// 社保参数存了版本但值坏：整月报错，field 是键（resolve 的检查在 calculate 开头）。
    #[test]
    fn a_bad_social_param_breaks_the_whole_month() {
        let rules = revalue(
            &rules_with_social(ym(2027, 1)),
            keys::BASE_BOUNDS,
            r#"{"upper":"1","lower":"2"}"#,
        );
        let error = calculate(&social_period(vec![jia()], rules)).expect_err("整月报错");
        assert_eq!(error.field, Some(keys::BASE_BOUNDS));
    }

    // ---------- 欠款认定用的两个纯函数（二期第 2 步开发方案 1.4.4） ----------

    /// 甲（四个险种本单位缴、基数 4,403.00、公积金可覆盖）算出来的行、项目和社保参数。
    /// 五个槽之和是 674.51（352.24 + 13.21 + 88.06 + 1.00 + 220.00）。
    fn jia_social_case(hpf_override: Option<i64>) -> (PayLineResult, Vec<PayItem>) {
        let mut jia = jia();
        jia.manual.clear();
        jia.social = own_all(440_300);
        if let Some(cents) = hpf_override {
            jia.overrides = vec![(p::SOCIAL_HPF.to_string(), cents)];
        }
        let input = social_period(vec![jia], rules_with_social(ym(2027, 1)));
        let line = calculate(&input).expect("算得出来").lines.remove(0);
        (line, input.items)
    }

    /// 甲的输入和社保参数（给 `social_person_total` 用）。
    fn jia_social_input(
        hpf_override: Option<i64>,
    ) -> (EmployeePayInput, Vec<PayItem>, crate::social::SocialParams) {
        let mut jia = jia();
        jia.manual.clear();
        jia.social = own_all(440_300);
        if let Some(cents) = hpf_override {
            jia.overrides = vec![(p::SOCIAL_HPF.to_string(), cents)];
        }
        let input = social_period(vec![jia], rules_with_social(ym(2027, 1)));
        let params = crate::pay_rule::resolve(&input.rules, input.month, input.tax_period)
            .expect("参数装得起来")
            .social
            .expect("社保参数有版本");
        (input.employees[0].clone(), input.items, params)
    }

    /// 应扣合计 = 五个槽之和；被覆盖的槽按覆盖值（与行上的数一致）。
    #[test]
    fn social_person_total_sums_the_five_slots_with_overrides() {
        let (employee, items, params) = jia_social_input(None);
        assert_eq!(
            social_person_total(&employee, &items, &params).expect("算得出来"),
            67_451
        );
        let (employee, items, params) = jia_social_input(Some(50_000));
        assert_eq!(
            social_person_total(&employee, &items, &params).expect("算得出来"),
            95_451
        );
    }

    /// own 缺基数：应扣合计报错、不按 0 猜（漏扣比多扣难查）。
    #[test]
    fn social_person_total_refuses_own_without_a_base() {
        let (mut employee, items, params) = jia_social_input(None);
        let pension = employee
            .social
            .iter_mut()
            .find(|entry| entry.kind == "pension")
            .expect("有养老");
        pension.base_cents = None;
        assert!(social_person_total(&employee, &items, &params).is_err());
    }

    /// 扣掉社保之前的实发 = 实发 + 五个槽。社保把实发压成负（考勤扣款 8,700.00 → 实发约 −671.51，
    /// 扣社保前约 +3.00）；加了覆盖时按覆盖值加回。
    #[test]
    fn net_before_social_adds_the_slot_amounts_back() {
        let (line, items) = jia_social_case(None);
        let net = line.net_cents.expect("计发的人有实发");
        assert_eq!(
            net_before_social(&line, &items).expect("算得出来"),
            Some(net + 67_451)
        );

        // 社保压成负的行：考勤扣掉全部应发，实发为负而扣社保之前不为负——自动记欠款的判定就是它
        let mut jia = jia();
        jia.manual = vec![(p::ATTENDANCE_DEDUCTION.to_string(), Some(870_000))];
        jia.social = own_all(440_300);
        let input = social_period(vec![jia], rules_with_social(ym(2027, 1)));
        let line = calculate(&input).expect("算得出来").lines.remove(0);
        let net = line.net_cents.expect("计发的人有实发");
        let before = net_before_social(&line, &input.items)
            .expect("算得出来")
            .expect("计发的人有实发");
        assert_eq!(before, net + 67_451);
        assert!(net < 0, "实发是负的：{net}");
        assert!(before >= 0, "扣掉社保之前不是负的：{before}");

        // 覆盖的槽按覆盖值（公积金覆盖成 500.00，比算出的 220.00 多 280.00）
        let (line, items) = jia_social_case(Some(50_000));
        let net = line.net_cents.expect("计发的人有实发");
        assert_eq!(
            net_before_social(&line, &items).expect("算得出来"),
            Some(net + 95_451)
        );
    }

    /// 没启用自动计算（五个槽没有项目、没有数）：扣掉社保之前的实发就是实发本身；
    /// 别的原因（考勤扣款）造成的负实发判定不出来，照旧走手工说明。
    #[test]
    fn without_social_slots_the_net_before_social_is_the_net() {
        let mut jia = jia();
        jia.manual = vec![(p::ATTENDANCE_DEDUCTION.to_string(), Some(900_000))];
        let input = PeriodInput {
            month: pay(2027, 3),
            tax_period: tax(2027, 4),
            items: items(),
            rules: rules_without_social(ym(2027, 1)),
            employees: vec![jia],
        };
        let line = calculate(&input).expect("算得出来").lines.remove(0);
        let net = line.net_cents.expect("计发的人有实发");
        assert!(net < 0, "这个例子实发是负的：{net}");
        assert_eq!(
            net_before_social(&line, &input.items).expect("算得出来"),
            Some(net)
        );
    }

    /// 不计发的人没有行、实发也是 `None`；应扣合计照算——欠款按它全额记（1.4.4）。
    #[test]
    fn the_arrears_helpers_work_for_a_not_included_person() {
        let mut bu = employee(2, "T0002", "卜十四", PayMethod::Annual, 36_000_000);
        bu.included = false;
        bu.social = own_all(440_300);
        let input = social_period(vec![bu], rules_with_social(ym(2027, 1)));
        let params = crate::pay_rule::resolve(&input.rules, input.month, input.tax_period)
            .expect("参数装得起来")
            .social
            .expect("社保参数有版本");
        assert_eq!(
            social_person_total(&input.employees[0], &input.items, &params).expect("算得出来"),
            67_451
        );
        let line = calculate(&input).expect("算得出来").lines.remove(0);
        assert_eq!(line.net_cents, None);
        assert_eq!(
            net_before_social(&line, &input.items).expect("算得出来"),
            None
        );
    }
}
