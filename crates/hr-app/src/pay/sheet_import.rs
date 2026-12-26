//! 工资表模板导入的用例（WP19）：读现行表格式的文件，预览成和粘贴一样的改动清单
//! （二期开发方案 3.6；存储与服务分册 4.9）。
//!
//! 文件按现行工资表的版式来：第一张工作表、表头在第 1 行，**按表头文字**认出考勤扣款、
//! 驻村补贴、七项代扣、备注几列，其余列（年度薪酬、公式列、序号）一律忽略。现行表没有工号列，
//! **按姓名认人**：同名多人或找不到的行是错误（[`AppError::Issues`]，一次把有问题的行都列出来）。
//!
//! 只读不写：返回的 [`EntryEditPreview`] 和粘贴预览是同一个格式（复用
//! [`preview_in`] 的同一段校验——名单、计发、项目来源、金额、负数、取整都在里面查），
//! 预览里的 `changes` 就是校验之后要去写的那一份，界面确认后**原样**交给
//! `set_entries(月份, &changes, EntrySource::Imported)`，本模块不做写入、不备份、不记日志
//! （写入的动作和日志都在 `set_entries` 里，和单格编辑、粘贴共用一条路）。
//!
//! 两处约定（存储与服务分册 4.9、总纲 8.2 第 13 条）：
//!
//! - 现行表里"代扣医疗"那一列是**合并数**（大病医疗并入医疗）：导入时只写进
//!   「代扣医疗基本险」一个项目，「大病医疗（固定金额）」那一项不动。文件里这一列接受
//!   现行表的写法「代扣医疗」，也接受项目自己的名称「代扣医疗基本险」。"这一列是合并数，
//!   大病医疗那一项保持原来的数"这句提醒画在界面的导入预览对话框顶部（界面分册 5.10，
//!   界面看到预览里有 `social_medical` 的格就提），契约的返回类型 [`EntryEditPreview`]
//!   没有放提醒的位置，服务层不带这句话。**写入语义不变，但有一道整批的拦截**：这个人的
//!   大病医疗那一格已经有正数、文件又给了合并列时，合并数原样进基本险会把大病医疗重复计
//!   一遍——这种组合整个预览被拒（[`FIELD_MERGED_MEDICAL`]），不给可以交给 `set_entries`
//!   的改动清单。
//! - 空格子不算改动：文件里没有数的格不生成改动，不会把库里已有的数清掉（要清一格，
//!   在文件里写 0 或在工资表里直接清）。整行姓名和各列都空白的行不是数据，跳过。
//!
//! 文件里的行序就是预览里格子的先后；真实文件的表头文字和现行表是否逐字一致**未核实**
//! （总纲问题 24），对不上时按界面分册 5.10 的说法调整这里认的表头。

use std::collections::{HashMap, HashSet};
use std::path::Path;

use hr_domain::DomainError;
use hr_domain::Issues;
use hr_domain::model::{Employee, EmployeeId};
use hr_domain::pay_model::codes::pay_item;
use hr_domain::pay_model::{PayItem, PayItemKind, PayMonth};
use hr_storage::repo;
use hr_storage::repo::employee::EmployeeQuery;
use rusqlite::Connection;

use crate::error::AppError;
use crate::pay::entries::preview_in;
use crate::pay::tax_import::{RawSheet, header_position, read_first_sheet};
use crate::pay::view::{EntryChange, EntryEditPreview};
use crate::pay::{ensure_editable, label_of, period_by_month};
use crate::service::HrService;

/// [`HrService::preview_sheet_import`] 被拒时（[`AppError::Issues`]）每一条问题的 `field`：
/// 这些行按姓名认不出人（姓名没填、找不到、同名多人、同一人出现两行），
/// 问题都出在"姓名"这一列上。
pub const FIELD_NAME_COLUMN: &str = "name_column";

/// [`HrService::preview_sheet_import`] 被拒时（[`AppError::Issues`]）每一条问题的 `field`：
/// 「代扣医疗」合并列会把这个人**已有数**的大病医疗重复计一遍（合并数原样进
/// 「代扣医疗基本险」，大病医疗那一项还留在原处）。每条问题指到一个员工，
/// 文字是"某（工号）的「代扣医疗」：…"；界面把它和[`FIELD_NAME_COLUMN`]的问题一样
/// 当问题清单逐条显示（每条一行的就地提示即可，不用定位到格子上）。
pub const FIELD_MERGED_MEDICAL: &str = "merged_medical";

/// 现行表里要认的手工列，按现行表的列序排（存储与服务分册 4.9："考勤扣款、驻村补贴、
/// 七项代扣、备注"；七项代扣是养老、其他养老、失业、其他失业、医疗（合并大病）、公积金
/// 六列七个项目——医疗那一列是两个项目的合并数）。年度薪酬、公式列、序号都不在里面。
const MANUAL_ITEM_CODES: [&str; 9] = [
    pay_item::ATTENDANCE_DEDUCTION,
    pay_item::VILLAGE_ALLOWANCE,
    pay_item::SOCIAL_PENSION,
    pay_item::SOCIAL_PENSION_OTHER,
    pay_item::SOCIAL_UNEMPLOYMENT,
    pay_item::SOCIAL_UNEMPLOYMENT_OTHER,
    pay_item::SOCIAL_MEDICAL,
    pay_item::SOCIAL_HPF,
    pay_item::REMARK,
];

/// 「代扣医疗」那一列在现行表里的写法：合并数那一列的现行表头（存储与服务分册 4.9）。
/// 项目自己的名称「代扣医疗基本险」也认。
const MERGED_MEDICAL_HEADER: &str = "代扣医疗";

/// 一个要认的手工列：项目编码、项目当前名称（按它对表头）、额外的现行表头写法。
struct ManualColumn<'a> {
    item: &'a PayItem,
    /// 现行表头里这一列的别的写法（现在只有合并医疗那一列有）。
    aliases: &'a [&'a str],
}

impl ManualColumn<'_> {
    /// 这一列认的表头文字：项目当前名称，加上现行表的写法。
    fn accepted(&self) -> Vec<&str> {
        let mut accepted = vec![self.item.name.as_str()];
        accepted.extend_from_slice(self.aliases);
        accepted
    }
}

/// 从当时的工资项目里找出要认的手工列（项目可改名，按名称对表头才跟得上）。
fn manual_columns(items: &[PayItem]) -> Vec<ManualColumn<'_>> {
    MANUAL_ITEM_CODES
        .iter()
        .filter_map(|code| {
            let item = items.iter().find(|item| item.code == *code)?;
            // 只有合并医疗那一列有现行表的别名写法
            let aliases: &[&str] = if item.code == pay_item::SOCIAL_MEDICAL {
                &[MERGED_MEDICAL_HEADER]
            } else {
                &[]
            };
            Some(ManualColumn { item, aliases })
        })
        .collect()
}

/// 把文件的表头认成"列位置 → 项目编码"。认不出任何手工列时报错——这多半不是
/// 现行表格式的文件。
fn match_columns(
    sheet: &RawSheet,
    columns: &[ManualColumn<'_>],
) -> Result<Vec<(usize, String)>, AppError> {
    let mut matched: Vec<(usize, String)> = Vec::new();
    for column in columns {
        let Some(at) = header_position(&sheet.headers, &column.accepted()) else {
            continue;
        };
        // 两个项目认到同一列时只认先来的那一个（合并医疗的两个写法都写在
        // `social_medical` 一个项目上，正常不会走到这里；真走到也不能一格写两个项目）
        if matched.iter().any(|(known_at, _)| *known_at == at) {
            continue;
        }
        matched.push((at, column.item.code.clone()));
    }
    if matched.is_empty() {
        return Err(AppError::message(format!(
            "工作表「{}」的第一行里认不出任何手工列（{}），这不像是现行表格式的工资表；\
             请用系统导出的工资表，或者按现行表的列名改一下表头",
            sheet.sheet,
            columns
                .iter()
                .map(|column| column.item.name.as_str())
                .collect::<Vec<_>>()
                .join("、")
        )));
    }
    // 按文件里列的先后排，预览里格子的顺序就跟着文件走
    matched.sort_by_key(|(at, _)| *at);
    Ok(matched)
}

/// 按姓名认人的对照表：姓名（去两端空白）→ 编号（没作废的员工里同名的都列出来）。
fn employees_by_name(conn: &Connection) -> Result<HashMap<String, Vec<EmployeeId>>, AppError> {
    let employees: Vec<Employee> = repo::employee::employees(conn, &EmployeeQuery::default())?;
    let mut by_name: HashMap<String, Vec<EmployeeId>> = HashMap::new();
    for employee in employees {
        by_name
            .entry(employee.input.name.trim().to_string())
            .or_default()
            .push(employee.id);
    }
    Ok(by_name)
}

impl HrService {
    /// 预览工资表模板文件（存储与服务分册 4.9）：只取手工列，预览和粘贴是同一个格式。
    ///
    /// 读文件在锁的外面做；认列、按姓名认人、拼出改动清单、校验都在只读连接里做，不写。
    /// 两类问题**整批被拒**（[`AppError::Issues`]，一次列出全部，不给预览——没有可以交给
    /// `set_entries` 的 `changes`，界面拿不到就不会写）：①按姓名认不出人的行
    /// （`field` 是 [`FIELD_NAME_COLUMN`]）；②「代扣医疗」合并列会把这个人已有数的大病医疗
    /// 重复计一遍的组合（`field` 是 [`FIELD_MERGED_MEDICAL`]）。认得出人、又没有双算组合的行
    /// 交给 [`preview_in`] 逐格校验，格级问题（不在名单、金额不对这类）记在格子上——
    /// **只有这一类** `set_entries` 会在写入时再校验一遍、整批不写；`error_cells` 不为 0 时
    /// 界面不许确认。已封账、已作废的月份报和写入时同一句话（预览也不让改）。
    pub fn preview_sheet_import(
        &self,
        month: PayMonth,
        path: &Path,
    ) -> Result<EntryEditPreview, AppError> {
        let sheet = read_first_sheet(path)?;
        self.read(|conn| {
            let period = period_by_month(conn, month)?;
            // 预览也不让改已封账的月份（preview_entries 同一句话）
            ensure_editable(conn, period.id)?;
            let items = repo::pay::pay_items(conn)?;
            let columns = manual_columns(&items);
            let matched = match_columns(&sheet, &columns)?;
            // 姓名列：按「姓名」项目当前的名称对表头，找不到再按字面"姓名"找
            let name_header = items
                .iter()
                .find(|item| item.code == pay_item::NAME)
                .map(|item| item.name.as_str())
                .unwrap_or(pay_item::NAME);
            let Some(name_at) = header_position(
                &sheet.headers,
                &[name_header, pay_item::NAME],
            ) else {
                return Err(AppError::message(format!(
                    "工作表「{}」的第一行要有「姓名」这一列：现行表没有工号，导入按姓名认人",
                    sheet.sheet
                )));
            };
            let by_name = employees_by_name(conn)?;

            let mut changes: Vec<EntryChange> = Vec::new();
            let mut problems: Vec<hr_domain::DomainError> = Vec::new();
            let mut seen: HashMap<EmployeeId, u32> = HashMap::new();
            for row in &sheet.rows {
                let name = row.cell(name_at).trim().to_string();
                let has_data = matched
                    .iter()
                    .any(|(at, _)| !row.cell(*at).trim().is_empty());
                // 整行（姓名和各手工列）都空白：不是数据，跳过
                if name.is_empty() && !has_data {
                    continue;
                }
                if name.is_empty() {
                    problems.push(hr_domain::DomainError::new(
                        FIELD_NAME_COLUMN,
                        format!(
                            "第 {} 行的姓名没有填；请补上姓名，或者把这一行删掉",
                            row.row_no
                        ),
                    ));
                    continue;
                }
                let matches = by_name.get(&name).map(Vec::as_slice).unwrap_or(&[]);
                match matches {
                    [] => {
                        problems.push(hr_domain::DomainError::new(
                            FIELD_NAME_COLUMN,
                            format!("第 {} 行：找不到叫「{name}」的员工；导入按姓名认人，请核对姓名", row.row_no),
                        ));
                    }
                    [employee] => {
                        // 同一个人在文件里出现两行：各列"后面的行赢"会让预览和看到的对不上，直接指出来
                        if let Some(first_row) = seen.insert(*employee, row.row_no) {
                            problems.push(hr_domain::DomainError::new(
                                FIELD_NAME_COLUMN,
                                format!(
                                    "第 {} 行：{name} 在第 {first_row} 行已经出现过，一个人只占一行；请把重复的行删掉",
                                    row.row_no
                                ),
                            ));
                            continue;
                        }
                        for (at, item_code) in &matched {
                            let raw = row.cell(*at).trim().to_string();
                            // 空格子不算改动：不把库里已有的数清掉
                            if raw.is_empty() {
                                continue;
                            }
                            let is_text = items
                                .iter()
                                .find(|item| &item.code == item_code)
                                .is_some_and(|item| item.kind == PayItemKind::Text);
                            let (amount_text, text) = if is_text {
                                (None, Some(raw))
                            } else {
                                (Some(raw), None)
                            };
                            changes.push(EntryChange {
                                employee: *employee,
                                item_code: item_code.clone(),
                                amount_text,
                                text,
                            });
                        }
                    }
                    many => {
                        problems.push(hr_domain::DomainError::new(
                            FIELD_NAME_COLUMN,
                            format!(
                                "第 {} 行：叫「{name}」的有 {} 人，认不出是哪一位；请先在员工档案里把姓名区分开，\
                                 或者直接在工资表里录入这一行",
                                row.row_no,
                                many.len()
                            ),
                        ));
                    }
                }
            }
            if !problems.is_empty() {
                return Err(AppError::Issues(Issues {
                    errors: problems,
                    warnings: Vec::new(),
                }));
            }
            // 「代扣医疗」合并列的双算防护（见 [`merged_medical_problems`]）：整批拒绝，不给预览——
            // 这道检查只在预览里，`set_entries` 的写入校验不认它，给出去的 changes 就拦不住了
            let problems = merged_medical_problems(conn, &period, &items, &changes)?;
            if !problems.is_empty() {
                return Err(AppError::Issues(Issues {
                    errors: problems,
                    warnings: Vec::new(),
                }));
            }
            // 和粘贴同一段校验：名单、计发、项目来源、金额、负数、取整都在里面查，
            // 有问题的格记在格子上，界面据此禁用"确认写入"；set_entries 写入时同一段再查一遍
            preview_in(conn, &period, &changes)
        })
    }
}

/// 「代扣医疗」合并列的双算防护（存储与服务分册 4.9"大病医疗那一项不动"的一个口子）：
/// 这个人「大病医疗（固定金额）」那一格**已经有正数**、文件又给了合并列时，把合并数原样写进
/// 「代扣医疗基本险」，大病医疗那一项还留在原处，两项相加的合计（Q）和税前扣除就把大病医疗
/// 重复计了一遍。让使用者自己改：把大病的数从合并数里减掉，或者先清掉大病医疗那一格。
/// 大病那一格是 0 或没有数时不拦——合并数原样写进基本险是对的；写入的语义不变（大病不动），
/// 这里拦的是会算错钱的那一种组合。
///
/// 返回的问题**整批拒绝**（调用方转成 [`AppError::Issues`]，不给预览）：这道检查只在预览里，
/// [`crate::pay::entries::set_entries_in`] 的写入校验（`check_entry_changes`）不认它——
/// 给出去的 `changes` 照样能写进去，所以不能只标格子。每条 `field` 是
/// [`FIELD_MERGED_MEDICAL`]，文字"某（工号）的「代扣医疗」：…"（界面按问题清单逐条显示）。
fn merged_medical_problems(
    conn: &Connection,
    period: &hr_domain::pay_model::PayPeriod,
    items: &[PayItem],
    changes: &[EntryChange],
) -> Result<Vec<DomainError>, AppError> {
    // 文件里给了合并列的人；没有就不查库
    let merged: HashSet<EmployeeId> = changes
        .iter()
        .filter(|change| change.item_code == pay_item::SOCIAL_MEDICAL)
        .map(|change| change.employee)
        .collect();
    if merged.is_empty() {
        return Ok(Vec::new());
    }
    let Some(critical) = items
        .iter()
        .find(|item| item.code == pay_item::SOCIAL_CRITICAL_ILLNESS)
    else {
        return Ok(Vec::new()); // 项目不在（预置的删不了；真没了就没有双算一说）
    };
    // 名单行 → 员工，看这个人的大病医疗那一格现在存了什么
    let member_of: HashMap<hr_domain::pay_model::PayMemberId, EmployeeId> =
        repo::pay::pay_members(conn, period.id)?
            .into_iter()
            .map(|member| (member.id, member.employee_id))
            .collect();
    let mut with_stored: HashMap<EmployeeId, i64> = HashMap::new();
    for entry in repo::pay::pay_entries(conn, period.id)? {
        if entry.item_id == critical.id
            && let Some(cents) = entry.amount_cents
            && cents > 0
            && let Some(employee) = member_of.get(&entry.member_id)
            && merged.contains(employee)
        {
            with_stored.insert(*employee, cents);
        }
    }
    // 每个有双算组合的人一条，按改动清单的先后排（就是文件里姓名列的先后）
    let mut problems = Vec::new();
    for employee in changes
        .iter()
        .filter(|change| change.item_code == pay_item::SOCIAL_MEDICAL)
        .map(|change| change.employee)
    {
        let Some(&stored) = with_stored.get(&employee) else {
            continue;
        };
        // 有外键指到员工，正常都在；真走到了也要让人认得出是哪一行
        let label = match repo::employee::employee(conn, employee)? {
            Some(who) => label_of(&who.input.employee_no, &who.input.name),
            None => format!("员工编号 {}（档案不存在）", employee.0),
        };
        problems.push(DomainError::new(
            FIELD_MERGED_MEDICAL,
            format!(
                "{label}的「代扣医疗」：这一列是合并数（含大病医疗），而「大病医疗（固定金额）」\
                 那一格现在是 {:.2} 元；把合并数原样写进「代扣医疗基本险」，大病医疗那一项保持原样，\
                 合计和税前扣除会把它重复计一遍。请把大病的数从这一格里减掉再导入，\
                 或先清掉大病医疗那一格",
                hr_domain::money::cents_to_yuan(stored)
            ),
        ));
    }
    Ok(problems)
}
