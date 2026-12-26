//! 一次性发放与补差的用例（WP15）：一次性发放、补发、补扣和税款差额的登记（单笔、一次给多个人）、修改、作废
//! （二期开发方案 3.1.7、3.6；存储与服务分册 4.6）。
//!
//! 一笔补差是"在某个**编辑中**的月份里、给名单里计发的某个人发或扣一笔带符号的钱"，挂在哪个月，钱就进哪个月的实发。
//! 几条规矩（各用例都照它做）：
//!
//! - **补发为正、补扣为负**，都必须关联原月份（不能是本月）、填原因；一次性发放不能是 0，原月份可空。补扣的负号由界面取
//!   （总纲 1.5 第 11 条），服务层只认符号；
//! - **选"不计税"必须选名目**，两个勾选（计入应发、计入工会经费基数）一律存 0——服务层不信任提交上来的勾选（二期方案 5.6
//!   "不计税的款项不进应发、不计工会经费"）；选别的计税方式时名目为空，两个勾选按表单填的写（总纲 3.6，第 2 轮修订）；
//! - **税款差额**（补充口径 C）是封账之后才发现的税额差异：挂在编辑中的月份上（所以不受原月份封账的影响）、关联一个
//!   **已封账**的原月份、固定不计税、金额带符号（正数是退还多扣的税款，负数是补收少扣的税款），名目要和符号对得上。
//!   计算时它只进实发（领域层第 10 步）；装配以后各月的个税累计时，原月份的已预扣税额 = 存下的 R − 挂在它上面的税款差额之和
//!   （`pay/input.rs`，WP9）。**退还的不能超过原月份那个人的"存下的 R − 已经登记的税款差额"**——差得比这还多，说明差异
//!   不止出在那一个月，要按月份分开登记，所以保存时就拦、不按 0 计（总纲 8.7）；补收（负数）只会让已预扣税额变大，没有上限；
//! - 已封账月份的结果不能修改（红线 4）：三个写用例在事务里第一件事调 [`ensure_editable`]，库里另有触发器作第二道；
//! - 不物理删除（红线 2）：登记错了只作废（标 `voided`），要原因；所属月份已封账的记录不能作废、也不能修改；
//! - 调用方提交上来的作废标记一律不采信（作废只走 [`HrService::void_adjustment`]）：校验之前先定好要存的那一份，校验和写入
//!   查的都是这一份；
//! - 每个写用例都记操作日志，摘要里不写金额（二期开发方案 1.5 第 6 条）：单笔登记、修改、作废的对象编号是记录编号，
//!   整批登记的是月份。
//!
//! 每个写用例拆成两层（存储与服务分册 3.1）：`HrService` 上的外壳只开事务、取环境、读一次时钟；`_in` 主体在调用方的事务里
//! 做事，时间和操作人由调用方用 [`Actor`] 传进来、自己不读时钟（总纲 WP39），演示数据在自己的事务里直接调它，走的才是和
//! 服务层一模一样的写入路径。

use std::collections::{HashMap, HashSet};

use hr_domain::DomainError;
use hr_domain::Issues;
use hr_domain::clock;
use hr_domain::model::codes;
use hr_domain::model::{Employee, EmployeeId};
use hr_domain::money;
use hr_domain::pay_model::{
    AdjustmentKind, NoTaxCategory, PayAdjustment, PayAdjustmentId, PayFormula, PayItemId, PayMonth,
    PayPeriod, PayPeriodId, PeriodStatus, TaxMethod,
};
use hr_storage::repo;
use hr_storage::repo::employee::EmployeeQuery;
use rusqlite::{Connection, Transaction};

use crate::HrService;
use crate::error::AppError;
use crate::pay::periods::Actor;
use crate::pay::view::{AdjustmentRow, AdjustmentTemplate};
use crate::pay::{add_cents, audit_in, ensure_editable, label_of, period_by_month, recalculate_in};
use crate::service::Context;

// ---------- 常量 ----------

/// 单笔登记、修改被拒时（[`AppError::Issues`]）每一条问题的 `field`：人员一栏（这个人不在名单里或本月不计发）。
pub const FIELD_EMPLOYEE: &str = "employee";
/// 同上：金额一栏。
pub const FIELD_AMOUNT: &str = "amount";
/// 同上：计税方式一栏。
pub const FIELD_TAX_METHOD: &str = "tax_method";
/// 同上：名目一栏。
pub const FIELD_CATEGORY: &str = "category";
/// 同上：原月份一栏。
pub const FIELD_ORIGIN_PERIOD: &str = "origin_period";
/// 同上：原因一栏。
pub const FIELD_REASON: &str = "reason";
/// 整批登记被拒时，指不到具体哪一个人的那一条的 `field`（传进来的员工编号在档案里找不到，工号也就无从得知）：表单上的
/// 人员一栏。能指到人的每一条，`field` 是那个人的工号（总纲 3.6 第 2 轮修订，界面据此在人员里选中他）。
pub const FIELD_PEOPLE: &str = "people";

/// 选了"单独计税"：这一种计税方式第 1 步还没有做（默认口径问题 2）。
const SEPARATE_TAX_HINT: &str = "单独计税第 1 步还没有做，请选并入当月或不计税";
/// 税款差额的原月份不是已封账的月份。
const TAX_DIFFERENCE_ORIGIN_HINT: &str =
    "税款差额要关联一个已封账的月份；这个月自己的差异在税额核对里处理";
/// 税款差额的名目和金额的符号对不上。
const TAX_DIFFERENCE_SIGN_HINT: &str = "退还多扣的税款金额要填正数；补收少扣的税款要填负数";
/// 关联的原月份在数据文件里找不到。
const ORIGIN_MISSING_HINT: &str = "关联的原月份在数据文件里找不到了，请重新选择";
/// 原因没填。
const REASON_REQUIRED_HINT: &str = "请填写原因，原因会记进操作日志";
/// 整批登记的日志里全列姓名时最多列几个人；再多就只列前两个加"等 N 人"（存储与服务分册 4.6）。
const NAMED_IN_FULL: usize = 3;

// ---------- 小件 ----------

/// 一笔补差落在谁名下：员工编号，和提示、日志里指人的写法。
struct Person {
    employee_id: EmployeeId,
    /// 工号；档案找不到时是空串。
    employee_no: String,
    /// `某（工号）`；档案找不到时是"员工编号 N（档案不存在）"。
    label: String,
}

/// 按员工编号取这个人（含已作废的档案——计发之后档案被作废的人，补差还要认得出是谁）。档案不存在不在这里报错，
/// 由名单那一步去拒（"不在名单里"）。
fn person_of(conn: &Connection, employee_id: EmployeeId) -> Result<Person, AppError> {
    Ok(match repo::employee::employee(conn, employee_id)? {
        Some(employee) => Person {
            employee_id,
            employee_no: employee.input.employee_no.clone(),
            label: label_of(&employee.input.employee_no, &employee.input.name),
        },
        None => Person {
            employee_id,
            employee_no: String::new(),
            label: format!("员工编号 {}（档案不存在）", employee_id.0),
        },
    })
}

/// 校验一条补差时查出来的一个问题。
struct Fault {
    /// 出在表单的哪一栏：单笔登记、修改被拒时，`Issues` 每一条的 `field` 是它，界面把提示放到那一栏下面。
    field: &'static str,
    /// 给使用者看的那句话，说清"哪一项、为什么、怎么改"。
    message: String,
}

impl Fault {
    /// 出在表单某一栏上的问题。
    fn on_field(field: &'static str, message: impl Into<String>) -> Self {
        Self {
            field,
            message: message.into(),
        }
    }

    /// 出在这一个人身上的问题（不在名单里、本月不计发）：那一句话已经带着"某（工号）"。
    fn about_person(message: String) -> Self {
        Self::on_field(FIELD_EMPLOYEE, message)
    }
}

/// 一份只有这几条问题的校验结果。
fn issues_of(errors: Vec<DomainError>) -> AppError {
    AppError::Issues(Issues {
        errors,
        warnings: Vec::new(),
    })
}

/// 单笔登记、修改被拒时的那一条：`field` 是出问题的那一栏，文字原样。
fn fault_of(fault: Fault) -> DomainError {
    DomainError {
        field: Some(fault.field),
        message: fault.message,
    }
}

/// 整批登记被拒时按人报的那一条：`field` 是这个人的工号、文字前面带"某（工号）："（总纲 3.6 第 2 轮修订，界面据此在
/// 人员里选中他、把他从选中里去掉）。这句话已经带着"某（工号）"的（"某（工号）不在……的名单里"）不再加一遍。
///
/// `DomainError.field` 的类型是 `&'static str`，而工号是库里的数据，只能让它活得和程序一样久（`String::leak`，
/// 同一期 `tax_data.rs` 期初累计数的做法）：一次被拒的登记最多漏掉"出错的人数"个工号那么长的十几个字节，
/// 不在任何循环里，可以接受。档案找不到的人没有工号，这一条指不到人，用 [`FIELD_PEOPLE`]。
fn person_issue_of(person: &Person, message: String) -> DomainError {
    DomainError {
        field: Some(if person.employee_no.is_empty() {
            FIELD_PEOPLE
        } else {
            person.employee_no.clone().leak()
        }),
        message: if message.starts_with(&person.label) {
            message
        } else {
            format!("{}：{message}", person.label)
        },
    }
}

/// 一条补差校验之后要存的那几栏：种类、金额、计税方式照提交的；名目按计税方式定；不计税的两个勾选一律是不勾
/// （服务层不采信提交上来的勾选）；原因去掉两头的空白。
struct Content {
    kind: AdjustmentKind,
    amount_cents: i64,
    tax_method: TaxMethod,
    category: Option<NoTaxCategory>,
    in_gross: bool,
    in_union_base: bool,
    reason: String,
    origin_period_id: Option<PayPeriodId>,
}

/// 校验一条补差的结果：通过了（带着要存的那一份），或者带着查出来的全部问题。
type Check = Result<Content, Vec<Fault>>;

/// 日志里指这一笔的写法：`补发（并入当月）`、`一次性发放（并入当月）`；不计税的括号里是名目——`税款差额（退还多扣的税款）`、
/// `补发（退票重发）`（存储与服务分册 4.6 的日志例子）。
fn describe(
    kind: AdjustmentKind,
    tax_method: TaxMethod,
    category: Option<NoTaxCategory>,
) -> String {
    let detail = match (tax_method, category) {
        (TaxMethod::None, Some(category)) => category.label(),
        (TaxMethod::None, None) => TaxMethod::None.label(),
        _ => tax_method.label(),
    };
    format!("{}（{detail}）", kind.label())
}

/// 日志里"关联哪个月"的那半句：`，关联 2026-11`；没有原月份时是空串。
fn origin_text(
    conn: &Connection,
    origin_period_id: Option<PayPeriodId>,
) -> Result<String, AppError> {
    Ok(match origin_period_id {
        None => String::new(),
        Some(id) => repo::pay::pay_period(conn, id)?.map_or_else(String::new, |origin| {
            format!("，关联 {}", origin.month.display())
        }),
    })
}

// ---------- 校验 ----------

/// 「代扣个人所得税」那个工资项目的编号：按公式槽找（预置项目，编码和公式槽都不能改，别的项目也占不了这个槽）。
fn income_tax_item(conn: &Connection) -> Result<PayItemId, AppError> {
    repo::pay::pay_items(conn)?
        .into_iter()
        .find(|item| item.formula == Some(PayFormula::IncomeTax))
        .map(|item| item.id)
        .ok_or_else(|| {
            AppError::message(
                "找不到「代扣个人所得税」这个工资项目，没法核对税款差额的退还上限；请检查工资项目",
            )
        })
}

/// 原月份这个人生效的 R：`pay_entry` 里他「代扣个人所得税」那一格的 `amount_cents`（存储与服务分册 4.6 第 6 条）。
/// 已封账的月份写不进去，它就是存下的 R——可能是改成扣缴端的数的那一个。
///
/// "这个人那个月扣过税"按累计装配的同一种认法（`pay/input.rs` 的 `TaxLedger`）：名单行还在名单里，而且那个月计发。
/// 不这样的都按 0 计：
/// - 没有名单行；
/// - 名单行已经置成不在名单里（手工移出、"重新取名单"移出）。重算只写还在名单里的人，这种人的格子不清、旧的 R 留在库里，
///   但装配以后各月的累计时不认他这个月的那一笔——上限要是照那一格旧的数算，退还就会放行、钱进了实发、累计却不动，
///   话里"实际扣了 ×× 元"也是个假数；
/// - 那个月不计发的人（他的 R 格本来就被重算清成空的；万一留着旧的数是坏数据，累计同样不认）；
/// - 名单行在、那一格是空的。
///
/// 已封账月份的名单行有触发器拦着改不了，所以登记时读到的就是封账时的样子。
fn stored_tax_of(
    conn: &Connection,
    origin: &PayPeriod,
    employee: EmployeeId,
) -> Result<i64, AppError> {
    let Some(member) = repo::pay::pay_member_of(conn, origin.id, employee)?
        .filter(|member| member.active && member.included)
    else {
        return Ok(0);
    };
    let tax_item = income_tax_item(conn)?;
    Ok(repo::pay::pay_entries_of(conn, member.id)?
        .into_iter()
        .find(|entry| entry.item_id == tax_item)
        .and_then(|entry| entry.amount_cents)
        .unwrap_or(0))
}

/// 挂在原月份上、这个人名下、没作废、而且所在月份没作废的税款差额的金额之和（带符号：已登记的退还让它变小、补收让它变大）。
/// 修改一条已有的记录时不算它自己（`except`）。
fn registered_differences(
    conn: &Connection,
    origin: PayPeriodId,
    employee: EmployeeId,
    except: Option<PayAdjustmentId>,
) -> Result<i64, AppError> {
    repo::pay::tax_differences_for_origins(conn, &[origin])?
        .into_iter()
        .filter(|record| record.employee_id == employee && Some(record.id) != except)
        .try_fold(0, |total, record| add_cents(total, record.amount_cents))
}

/// 校验一条要登记的补差（存储与服务分册 4.6 的校验顺序）。单笔登记、修改和整批登记用同一段。
///
/// 1. 这个人在本月的名单里、还在名单上、本月计发——否则"某（工号）不在 YYYY-MM 的名单里或本月不计发"；
/// 2. 种类和金额的正负号：补发为正、补扣为负、一次性发放不能为 0（税款差额的正负号在第 5 条查）；
/// 3. 计税方式：单独计税第 1 步还没有做；不计税必须选名目，选别的计税方式时名目为空；税款差额固定不计税；
/// 4. 原月份：补发、补扣必填、存在、不能是本月；一次性发放可空（填了就要存在）；税款差额必须是已封账的月份；
/// 5. 税款差额的名目和符号要对得上：正数是"退还多扣的税款"，负数是"补收少扣的税款"；
/// 6. 税款差额是退还（正数）时，不能超过原月份这个人的"存下的 R − 已经登记的税款差额"（修改时不算它自己）；
///    上限因为坏数据小于 0 时，话里按 0.00 说；
/// 7. 原因非空。
///
/// 几条互不相干的问题一起带回去（表单上一次都标出来）；后面一条要靠前面一条的前提时（例如名目和符号对不对得上，
/// 得先是不计税、又有名目），前提不成立就不再查它。两个勾选不是校验，是定下来要存的数（第 8 条），在 [`Content`] 里。
///
/// `except` 是正在修改的那条记录的编号：算"已经登记的税款差额"时不把它自己算进去。
fn check_adjustment(
    conn: &Connection,
    period: &PayPeriod,
    person: &Person,
    adjustment: &PayAdjustment,
    except: Option<PayAdjustmentId>,
) -> Result<Check, AppError> {
    let mut faults = Vec::new();
    let month = period.month.display();

    // 1. 名单
    let paid_member = repo::pay::pay_member_of(conn, period.id, person.employee_id)?
        .is_some_and(|member| member.active && member.included);
    if !paid_member {
        faults.push(Fault::about_person(format!(
            "{}不在 {month} 的名单里或本月不计发，补差要挂在计发的人名下",
            person.label
        )));
    }

    // 2. 种类和金额的正负号
    let cents = adjustment.amount_cents;
    match adjustment.kind {
        AdjustmentKind::BackPay if cents <= 0 => {
            faults.push(Fault::on_field(FIELD_AMOUNT, "补发的金额要大于 0"));
        }
        AdjustmentKind::BackDeduct if cents >= 0 => {
            faults.push(Fault::on_field(
                FIELD_AMOUNT,
                "补扣是从工资里扣回来的，金额要填负数",
            ));
        }
        AdjustmentKind::OneOff if cents == 0 => {
            faults.push(Fault::on_field(FIELD_AMOUNT, "一次性发放的金额不能是 0"));
        }
        _ => {}
    }

    // 3. 计税方式和名目
    let is_tax_difference = adjustment.kind == AdjustmentKind::TaxDifference;
    if is_tax_difference {
        if adjustment.tax_method != TaxMethod::None {
            faults.push(Fault::on_field(
                FIELD_TAX_METHOD,
                "税款差额不计税，请把计税方式改成不计税",
            ));
        }
    } else if adjustment.tax_method == TaxMethod::Separate {
        faults.push(Fault::on_field(FIELD_TAX_METHOD, SEPARATE_TAX_HINT));
    }
    match (adjustment.tax_method, adjustment.category) {
        (TaxMethod::None, None) => {
            faults.push(Fault::on_field(
                FIELD_CATEGORY,
                "选了「不计税」，请选一个名目",
            ));
        }
        (TaxMethod::None, _) => {}
        (_, Some(_)) => {
            faults.push(Fault::on_field(
                FIELD_CATEGORY,
                "只有「不计税」的才选名目，请把名目清空",
            ));
        }
        (_, None) => {}
    }

    // 4. 原月份
    let origin = adjustment
        .origin_period_id
        .map(|id| repo::pay::pay_period(conn, id))
        .transpose()?
        .flatten();
    let origin_missing = adjustment.origin_period_id.is_some() && origin.is_none();
    if origin_missing {
        faults.push(Fault::on_field(FIELD_ORIGIN_PERIOD, ORIGIN_MISSING_HINT));
    }
    match adjustment.kind {
        AdjustmentKind::BackPay | AdjustmentKind::BackDeduct => {
            // 名目是"补扣欠扣"的补扣不关联原月份也行（二期第 2 步开发方案 1.4.4）：欠款是几个月累积的，
            // 不对应单一原月份；手工补扣欠款和程序自动补扣都走这一条。其余补发、补扣仍必填
            let arrears_deduct = adjustment.kind == AdjustmentKind::BackDeduct
                && adjustment.category == Some(NoTaxCategory::Arrears);
            if adjustment.origin_period_id.is_none() && !arrears_deduct {
                faults.push(Fault::on_field(
                    FIELD_ORIGIN_PERIOD,
                    "补发、补扣要关联原来的月份",
                ));
            } else if let Some(found) = &origin
                && found.id == period.id
            {
                faults.push(Fault::on_field(
                    FIELD_ORIGIN_PERIOD,
                    "补发、补扣关联的原月份不能是本月",
                ));
            }
        }
        // 原月份找不到的那一条上面已经记下了，不再重复记"不是已封账的月份"
        AdjustmentKind::TaxDifference
            if !origin_missing
                && !origin
                    .as_ref()
                    .is_some_and(|origin| origin.status == PeriodStatus::Closed) =>
        {
            faults.push(Fault::on_field(
                FIELD_ORIGIN_PERIOD,
                TAX_DIFFERENCE_ORIGIN_HINT,
            ));
        }
        _ => {}
    }

    // 5、6. 税款差额的名目和符号、退还的上限（前提是原月份已封账；不是的话上面已经记下了）
    let closed_origin = origin
        .as_ref()
        .filter(|origin| origin.status == PeriodStatus::Closed);
    if is_tax_difference
        && adjustment.tax_method == TaxMethod::None
        && let Some(category) = adjustment.category
    {
        let sign_matches = match category {
            NoTaxCategory::RefundTax => cents > 0,
            NoTaxCategory::CollectTax => cents < 0,
            _ => false,
        };
        if !sign_matches {
            faults.push(Fault::on_field(FIELD_AMOUNT, TAX_DIFFERENCE_SIGN_HINT));
        } else if cents > 0
            && let Some(origin) = closed_origin
        {
            let withheld = stored_tax_of(conn, origin, person.employee_id)?;
            let registered = registered_differences(conn, origin.id, person.employee_id, except)?;
            let cap = withheld
                .checked_sub(registered)
                .ok_or_else(|| AppError::message("金额超出系统能计算的范围"))?;
            if cents > cap {
                faults.push(Fault::on_field(
                    FIELD_AMOUNT,
                    format!(
                        "{} 在系统里实际扣了 {} 元，最多还能退 {} 元；差得比这还多，说明差异不止出在那一个月，请按月份分开登记",
                        origin.month.display(),
                        money::format_cents(withheld),
                        // 正常数据下上限不会小于 0（每一笔登记时都过了这一条）；真小于 0 时按 0.00 说
                        money::format_cents(cap.max(0))
                    ),
                ));
            }
        }
    }

    // 7. 原因
    if adjustment.reason.trim().is_empty() {
        faults.push(Fault::on_field(FIELD_REASON, REASON_REQUIRED_HINT));
    }

    if !faults.is_empty() {
        return Ok(Err(faults));
    }

    // 8. 两个勾选：不计税的一律不勾（税款差额也是不计税的），别的按表单填的写
    let untaxed = adjustment.tax_method == TaxMethod::None;
    Ok(Ok(Content {
        kind: adjustment.kind,
        amount_cents: cents,
        tax_method: adjustment.tax_method,
        category: adjustment.category,
        in_gross: adjustment.in_gross && !untaxed,
        in_union_base: adjustment.in_union_base && !untaxed,
        reason: adjustment.reason.trim().to_string(),
        origin_period_id: adjustment.origin_period_id,
    }))
}

/// 按校验定下来的内容拼出要写进库里的那一笔记录（新增：编号还是 0，写入时回填）。作废标记固定为"没作废"。
fn record_of(period: &PayPeriod, person: &Person, content: &Content) -> PayAdjustment {
    PayAdjustment {
        id: PayAdjustmentId(0),
        period_id: period.id,
        employee_id: person.employee_id,
        kind: content.kind,
        amount_cents: content.amount_cents,
        tax_method: content.tax_method,
        category: content.category,
        in_gross: content.in_gross,
        in_union_base: content.in_union_base,
        reason: content.reason.clone(),
        origin_period_id: content.origin_period_id,
        // 界面上登记的一定是使用者手工的；自动生成的"补扣欠款"记录由计算那条路写（二期第 2 步开发方案 1.4.4）
        auto: false,
        voided: false,
    }
}

/// 整批登记的模板就是要给每个人登记的内容（校验之前的那一份；两个勾选、原因由校验定下来）。
fn content_of(template: &AdjustmentTemplate) -> Content {
    Content {
        kind: template.kind,
        amount_cents: template.amount_cents,
        tax_method: template.tax_method,
        category: template.category,
        in_gross: template.in_gross,
        in_union_base: template.in_union_base,
        reason: template.reason.clone(),
        origin_period_id: template.origin_period_id,
    }
}

// ---------- 用例的主体（在调用方的事务里；演示数据在自己的事务里直接调） ----------

/// 登记或修改一笔补差的主体（存储与服务分册 4.6 `save_adjustment`）。`adjustment.id` 是 0 就是新增，保存后编号回填；
/// 被拒时什么都不写，传进来的 `adjustment` 也不变。保存后在同一个事务里重算一遍。
///
/// 封账的拦截在外壳里（事务里第一件事），这里拿到的是编辑中的月份 `period`。校验的顺序：
/// 1. 修改时这一笔要在库里、没作废，还是原来那个月份、原来那个人（所属月份和人不能改：要换请作废后重新登记）；
/// 2. [`check_adjustment`] 的各条，修改时算"已经登记的税款差额"不把它自己算进去。
///
/// 被拒时是 [`AppError::Issues`]：每一条的 `field` 是出问题的那一栏（[`FIELD_AMOUNT`] 等），界面把提示放到那一栏下面。
pub(crate) fn save_adjustment_in(
    tx: &Transaction<'_>,
    ctx: &Context,
    actor: &Actor<'_>,
    period: &PayPeriod,
    adjustment: &mut PayAdjustment,
) -> Result<(), AppError> {
    let Actor { at, operator } = *actor;

    // 1. 修改：这一笔要在库里、没作废，还是原来那个月份、原来那个人
    let stored = if adjustment.id.0 == 0 {
        None
    } else {
        match repo::pay::pay_adjustment(tx, adjustment.id)? {
            None => {
                return Err(AppError::message(
                    "要修改的这笔补差在数据文件里找不到了，请关掉对话框重新打开",
                ));
            }
            Some(stored) if stored.voided => {
                return Err(AppError::message("这笔补差已经作废，不能再修改"));
            }
            Some(stored)
                if stored.period_id != period.id
                    || stored.employee_id != adjustment.employee_id =>
            {
                return Err(AppError::message(
                    "修改时不能换月份或换人；要登记到别的月份或别人名下，请作废后重新登记",
                ));
            }
            Some(stored) => Some(stored),
        }
    };

    // 2. 校验。要存的那一份以校验定下来的为准，不采信调用方填的作废标记和两个勾选
    let person = person_of(tx, adjustment.employee_id)?;
    let content = check_adjustment(
        tx,
        period,
        &person,
        adjustment,
        stored.as_ref().map(|stored| stored.id),
    )?
    .map_err(|faults| issues_of(faults.into_iter().map(fault_of).collect()))?;
    let mut saved = record_of(period, &person, &content);
    saved.id = stored
        .as_ref()
        .map_or(PayAdjustmentId(0), |stored| stored.id);

    // 3. 写入（新增回填编号）或修改
    let is_new = stored.is_none();
    if is_new {
        repo::pay::insert_pay_adjustment(tx, &mut saved, at, operator)?;
    } else {
        repo::pay::update_pay_adjustment(tx, &saved, at, operator)?;
    }
    *adjustment = saved;

    // 4. 重算：并入当月的补发让 R 变、J 不变；不计税的让 V 变、R 不变；税款差额只进实发
    recalculate_in(tx, at, ctx, period, operator)?;

    // 5. 日志（不写金额）
    let what = if is_new {
        format!("给 {}登记", person.label)
    } else {
        format!("修改 {}的", person.label)
    };
    audit_in(
        tx,
        at,
        operator,
        codes::audit::ADJUST,
        codes::entity::PAY_ADJUSTMENT,
        &adjustment.id.to_string(),
        format!(
            "{} {what}{}{}；原因：{}",
            period.month.display(),
            describe(content.kind, content.tax_method, content.category),
            origin_text(tx, content.origin_period_id)?,
            content.reason
        ),
    )
}

/// 整批登记的主体（存储与服务分册 4.6 `save_adjustments`）：给 `employees` 里的每个人登记同样的一笔。返回登记了几人。
///
/// 封账的拦截在外壳里（事务里第一件事），这里拿到的是编辑中的月份 `period`。
/// 1. `employees` 里同一个人出现两次直接拒：退还的上限是按库里已登记的数判的，同一个人的两笔各自都过、合起来会超
///    （总纲 3.6 第 3 轮修订）；
/// 2. 按传入的顺序逐个过和单笔登记同一段校验（[`check_adjustment`]）。**有任何一人不过就整批不写**——
///    [`AppError::Issues`] 的每一条 `field` 是那个人的工号、文字前面带"某（工号）："；
/// 3. 全过才按传入的顺序逐条写入，重算只做一次，记一条日志。
///
/// 一个都没选时什么都不做（不写、不重算、不记日志），返回 0。
pub(crate) fn save_adjustments_in(
    tx: &Transaction<'_>,
    ctx: &Context,
    actor: &Actor<'_>,
    period: &PayPeriod,
    template: &AdjustmentTemplate,
    employees: &[EmployeeId],
) -> Result<usize, AppError> {
    let Actor { at, operator } = *actor;

    // 1. 同一个人出现两次直接拒（几个人重复就是几条）
    let mut seen: HashSet<EmployeeId> = HashSet::new();
    let mut people: Vec<Person> = Vec::with_capacity(employees.len());
    let mut duplicates: Vec<Person> = Vec::new();
    for employee in employees {
        let person = person_of(tx, *employee)?;
        if seen.insert(person.employee_id) {
            people.push(person);
        } else if !duplicates
            .iter()
            .any(|known| known.employee_id == person.employee_id)
        {
            duplicates.push(person);
        }
    }
    if !duplicates.is_empty() {
        return Err(issues_of(
            duplicates
                .iter()
                .map(|person| {
                    person_issue_of(
                        person,
                        format!("{}在名单里出现了两次，请只留一行", person.label),
                    )
                })
                .collect(),
        ));
    }
    if people.is_empty() {
        return Ok(0);
    }

    // 2. 逐人校验。有任何一人不过就整批不写（这里只是收集，还没有动库）
    let mut checked: Vec<(Person, Content)> = Vec::with_capacity(people.len());
    let mut errors = Vec::new();
    let draft_content = content_of(template);
    for person in people {
        let draft = record_of(period, &person, &draft_content);
        match check_adjustment(tx, period, &person, &draft, None)? {
            Ok(content) => checked.push((person, content)),
            Err(faults) => errors.extend(
                faults
                    .into_iter()
                    .map(|fault| person_issue_of(&person, fault.message)),
            ),
        }
    }
    if !errors.is_empty() {
        return Err(issues_of(errors));
    }

    // 3. 全过才按传入的顺序写入；重算只做一次；一条日志
    for (person, content) in &checked {
        let mut saved = record_of(period, person, content);
        repo::pay::insert_pay_adjustment(tx, &mut saved, at, operator)?;
    }
    recalculate_in(tx, at, ctx, period, operator)?;

    let (first_person, first) = &checked[0];
    // 不超过 3 人时全列姓名，多了列前两个加"等 N 人"
    let names = if checked.len() <= NAMED_IN_FULL {
        checked
            .iter()
            .map(|(person, _)| person.label.as_str())
            .collect::<Vec<_>>()
            .join("、")
    } else {
        format!(
            "{}、{}等 {} 人",
            first_person.label,
            checked[1].0.label,
            checked.len()
        )
    };
    audit_in(
        tx,
        at,
        operator,
        codes::audit::ADJUST,
        codes::entity::PAY_ADJUSTMENT,
        &period.month.display(),
        format!(
            "{} 给 {names}登记了同样的一笔{}{}；原因：{}",
            period.month.display(),
            describe(first.kind, first.tax_method, first.category),
            origin_text(tx, first.origin_period_id)?,
            first.reason
        ),
    )?;
    Ok(checked.len())
}

/// 作废一笔补差的主体（存储与服务分册 4.6 `void_adjustment`）：只标 `voided`，不删除；然后在同一个事务里重算一遍
/// （R、V 恢复）。所属月份已封账时在外壳里就被拒了，这里拿到的是编辑中的月份 `period`，`record` 是挂在它上面的那一笔。
/// 原因必填，记进操作日志。
pub(crate) fn void_adjustment_in(
    tx: &Transaction<'_>,
    ctx: &Context,
    actor: &Actor<'_>,
    period: &PayPeriod,
    record: &PayAdjustment,
    reason: &str,
) -> Result<(), AppError> {
    let Actor { at, operator } = *actor;
    let reason = reason.trim();
    if reason.is_empty() {
        return Err(AppError::message("作废补差要填写原因，原因会记进操作日志"));
    }
    if record.voided {
        return Err(AppError::message("这笔补差已经作废"));
    }
    repo::pay::void_pay_adjustment(tx, record.id, at, operator)?;
    recalculate_in(tx, at, ctx, period, operator)?;

    let person = person_of(tx, record.employee_id)?;
    audit_in(
        tx,
        at,
        operator,
        codes::audit::VOID,
        codes::entity::PAY_ADJUSTMENT,
        &record.id.to_string(),
        format!(
            "作废 {} 给 {}登记的{}{}；原因：{reason}",
            period.month.display(),
            person.label,
            describe(record.kind, record.tax_method, record.category),
            origin_text(tx, record.origin_period_id)?
        ),
    )
}

// ---------- 只读 ----------

/// 某个月的补差清单（`adjustments`）：含作废的，按登记先后；工号、姓名在这里翻译好（档案已作废的人也认得出是谁）。
fn adjustment_rows_in(
    conn: &Connection,
    period_id: PayPeriodId,
) -> Result<Vec<AdjustmentRow>, AppError> {
    // 一次读出全部员工（含作废的）在内存里查，不做"每一笔查一遍"
    let employees: HashMap<EmployeeId, Employee> = repo::employee::employees(
        conn,
        &EmployeeQuery {
            include_voided: true,
            ..EmployeeQuery::default()
        },
    )?
    .into_iter()
    .map(|employee| (employee.id, employee))
    .collect();
    let mut rows = Vec::new();
    for record in repo::pay::pay_adjustments(conn, Some(period_id), None, true)? {
        let (employee_no, name) = match employees.get(&record.employee_id) {
            Some(employee) => (
                employee.input.employee_no.clone(),
                employee.input.name.clone(),
            ),
            // 记录有外键指到员工，正常不会走到这里；真走到了也要让人认得出是哪一行
            None => (
                String::new(),
                format!("（员工编号 {} 的档案不存在）", record.employee_id.0),
            ),
        };
        rows.push(AdjustmentRow {
            auto: record.auto,
            record,
            employee_no,
            name,
        });
    }
    Ok(rows)
}

// ---------- 用例的外壳 ----------

impl HrService {
    /// 某个月的一次性发放与补差清单：含作废的，按登记先后；每一行带着工号、姓名。只读。
    /// 已封账的月份也能看（事后查）。这个月还没建时报"还没有建立"。
    pub fn adjustments(&self, month: PayMonth) -> Result<Vec<AdjustmentRow>, AppError> {
        self.read(|conn| {
            let period = period_by_month(conn, month)?;
            adjustment_rows_in(conn, period.id)
        })
    }

    /// 登记或修改一笔一次性发放、补发、补扣或税款差额：`adjustment.id` 是 0 就是新增，保存后编号回填。保存后自动重算整月。
    ///
    /// 只能挂在编辑中的月份：已封账、已作废的月份报那句固定的话（二期开发方案 2.3）。补差要挂在计发的人名下；
    /// 补发为正、补扣为负（负号由界面取）、补发补扣必须关联原月份并填原因；不计税必须选名目，两个勾选一律存 0；
    /// 税款差额必须关联已封账的原月份、符号和名目对得上，退还的不能超过原月份那个人"存下的 R − 已登记的税款差额"
    /// （模块说明）。被拒时是 [`AppError::Issues`]，每一条的 `field` 是出问题的那一栏；什么都不写。
    /// 修改时所属月份和人不改。
    pub fn save_adjustment(&self, adjustment: &mut PayAdjustment) -> Result<(), AppError> {
        self.transaction(|tx| {
            let ctx = Context::load(tx)?;
            // 针对月份的写用例：第一件事是封账的拦截
            let period = ensure_editable(tx, adjustment.period_id)?;
            let now = clock::now_text();
            let actor = Actor {
                at: &now,
                operator: &self.operator,
            };
            save_adjustment_in(tx, &ctx, &actor, &period, adjustment)
        })
    }

    /// 一次给多个人登记同样的一笔（总纲 3.6，修订版加）：一个事务里按 [`Self::save_adjustment`] 同样的顺序逐人校验，
    /// 有任何一人不过就整批不写（[`AppError::Issues`] 每一条的 `field` 是那个人的工号，文字前面带"某（工号）："，
    /// 界面据此标出他）；名单里同一个人出现两次直接拒。全过才写入、只重算一次、记一条日志。返回登记了几人。
    ///
    /// 只能挂在编辑中的月份。一个都没选时什么都不做，返回 0。
    pub fn save_adjustments(
        &self,
        month: PayMonth,
        template: &AdjustmentTemplate,
        employees: &[EmployeeId],
    ) -> Result<usize, AppError> {
        self.transaction(|tx| {
            let ctx = Context::load(tx)?;
            let period = period_by_month(tx, month)?;
            // 针对月份的写用例：写入之前第一件事是封账的拦截
            ensure_editable(tx, period.id)?;
            let now = clock::now_text();
            let actor = Actor {
                at: &now,
                operator: &self.operator,
            };
            save_adjustments_in(tx, &ctx, &actor, &period, template, employees)
        })
    }

    /// 作废一笔补差（要原因，记进操作日志）。只标作废、不删除；作废后自动重算整月，R 和 V 恢复。
    /// 所属月份已封账或已作废时报那句固定的话。
    pub fn void_adjustment(&self, id: PayAdjustmentId, reason: &str) -> Result<(), AppError> {
        self.transaction(|tx| {
            let ctx = Context::load(tx)?;
            // 先读出这一笔才知道它挂在哪个月（读不是写）；拦截仍然是写入之前的第一件事
            let Some(record) = repo::pay::pay_adjustment(tx, id)? else {
                return Err(AppError::message(
                    "要作废的这笔补差在数据文件里找不到了，请关掉对话框重新打开",
                ));
            };
            let period = ensure_editable(tx, record.period_id)?;
            let now = clock::now_text();
            let actor = Actor {
                at: &now,
                operator: &self.operator,
            };
            void_adjustment_in(tx, &ctx, &actor, &period, &record, reason)
        })
    }
}
