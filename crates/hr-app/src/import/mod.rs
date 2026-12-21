//! 导入现有花名册（设计方案第 8 节）：五步向导背后的流程。
//!
//! 1. 选文件：读出工作表、标题、表头，猜每张表是哪张名册（[`HrService::scan_workbook`]）。
//! 2. 字段对应：先按上次保存的模板，再按表头文字自动对应；认不出的列由使用者手工选（[`HrService::plan_sheet`]）。
//! 3. 标准化：合并单元格向下补齐，一格多条信息的拆开（`normalize`）。
//! 4. 校验与预览：逐行给出错误和提醒（[`HrService::import_preview`]）。
//! 5. 确认写入：自动备份后在一个事务里写库，保存每一行的原始值（[`HrService::import_apply`]）。
//!
//! 读文件和标准化不碰数据库；校验和写入各在一个连接里完成，写入前再校验一遍，
//! 保证写进去的就是预览里看到的。文件是使用者自己的花名册，内容不进日志。

mod normalize;
mod read;
mod validate;
mod write;

use std::hash::{DefaultHasher, Hash, Hasher};
use std::path::{Path, PathBuf};

use hr_domain::import_map::{self, HeaderTemplate};
use hr_domain::model::RosterKind;
use hr_domain::model::codes;
use hr_domain::roster;
use hr_storage::backup;
use hr_storage::repo;

use crate::error::AppError;
use crate::service::{Context, HrService};
pub use read::{ScannedSheet, ScannedWorkbook};
use validate::{CheckOptions, CheckState, CheckedPerson};
pub use validate::{OnExisting, RowAction};

/// 保存对应模板的设置键前缀，后面接名册编码。
const TEMPLATE_PREFIX: &str = "import.template.";

/// 一个工作表的导入安排：它对应哪张名册、每一列对应名册的哪一列。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SheetPlan {
    /// 工作表名。
    pub sheet: String,
    pub kind: RosterKind,
    /// 表头各列的文字，来自文件。
    pub header: Vec<String>,
    /// 表头各列对应的列键，和 `header` 一一对应；`None` 表示这一列不导入。
    pub columns: Vec<Option<String>>,
}

impl SheetPlan {
    /// 表头各列对应的列键；对不上这张名册的列的当作"不导入"。
    pub(crate) fn keys(&self) -> Vec<Option<&'static str>> {
        let known = roster::columns(self.kind, "");
        self.columns
            .iter()
            .map(|key| {
                key.as_deref()
                    .and_then(|key| known.iter().find(|column| column.key == key))
                    .map(|column| column.key)
            })
            .collect()
    }
}

/// 一次导入的完整安排：哪些工作表、怎么对应、库里有问题的怎么办。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImportPlan {
    pub path: PathBuf,
    /// 要导入的工作表；没列在这里的工作表不动。
    pub sheets: Vec<SheetPlan>,
    /// 库里没有的单位、部门、职务、职级和字典取值自动新增。
    pub add_missing: bool,
    /// 身份证号（或姓名）已经在库里的人怎么办。
    pub on_existing: OnExisting,
}

/// 预览里的一行。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PreviewRow {
    pub sheet: String,
    /// Excel 里的行号。
    pub row_no: u32,
    pub name: String,
    /// 将来（或已经）的工号。
    pub employee_no: String,
    pub action: RowAction,
    /// 错误：出问题的列和说明。有错误的行不能导入。
    pub errors: Vec<(String, String)>,
    /// 提醒：可以带着继续。
    pub warnings: Vec<(String, String)>,
    /// 这一行将导入的内容概要，例如 `在岗 · 投资部 · 职员 · R5 · 合同 2 份`。
    pub outline: String,
}

/// 一次导入的预览。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ImportPreview {
    pub rows: Vec<PreviewRow>,
    pub will_insert: usize,
    pub will_update: usize,
    pub will_skip: usize,
    /// 有错误的行数；不为 0 时不能导入。
    pub error_rows: usize,
    /// 这次导入会自动新增的单位、部门、职务、职级和取值，例如 `部门「投资部」`。
    pub new_items: Vec<String>,
    /// `new_items` 按类别数出来的数量：类别名称和数量，例如 `("部门", 3)`，顺序和清单一致。
    /// 界面上先只显示这一行数量，整份清单收起来。
    pub new_item_counts: Vec<(String, usize)>,
}

/// 一次导入的结果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImportResult {
    /// 导入之前自动做的备份。
    pub backup: PathBuf,
    /// 这次导入的批次号。
    pub batch_id: i64,
    pub inserted: usize,
    pub updated: usize,
    pub skipped: usize,
}

/// 校验的结果：每个工作表的每一行，加上这次导入要新增的档案和取值。
struct Checked {
    sheets: Vec<Vec<CheckedPerson>>,
    new_items: Vec<String>,
    new_item_counts: Vec<(String, usize)>,
}

impl HrService {
    /// 第一步：读文件，列出工作表。不碰数据库。
    pub fn scan_workbook(path: &Path) -> Result<ScannedWorkbook, AppError> {
        read::scan(path)
    }

    /// 某张名册上次保存的对应模板；没保存过时是 `None`。
    pub fn import_template(&self, kind: RosterKind) -> Result<Option<HeaderTemplate>, AppError> {
        self.read(|conn| template_of(conn, kind))
    }

    /// 保存某张名册的对应模板，下次导入先按它来。
    pub fn save_import_template(&self, plan: &SheetPlan) -> Result<(), AppError> {
        let template = HeaderTemplate::from_mapping(&plan.header, &plan.keys());
        let json = serde_json::to_string(&template)
            .map_err(|err| AppError::message(format!("模板保存失败：{err}")))?;
        self.transaction(|tx| {
            repo::system::set_setting(
                tx,
                &format!("{}{}", TEMPLATE_PREFIX, plan.kind.code()),
                &json,
                &hr_domain::clock::now_text(),
            )?;
            Ok(())
        })
    }

    /// 第二步：一个工作表的默认安排——先按保存的模板，再按表头文字自动对应。
    pub fn plan_sheet(
        &self,
        kind: RosterKind,
        sheet: &ScannedSheet,
    ) -> Result<SheetPlan, AppError> {
        self.read(|conn| {
            let ctx = Context::load(conn)?;
            let template = template_of(conn, kind)?;
            let columns = import_map::map_with_template(
                kind,
                &sheet.header,
                &ctx.group_entry_label,
                template.as_ref(),
            )
            .into_iter()
            .map(|key| key.map(str::to_string))
            .collect();
            Ok(SheetPlan {
                sheet: sheet.name.clone(),
                kind,
                header: sheet.header.clone(),
                columns,
            })
        })
    }

    /// 某张名册的列，表头文字里的参数（"进入上级体系时间"的叫法）按系统设置填好。
    /// 界面第二步"这一列对应名册的哪一列"的下拉用它，和导出时的表头保持一致。
    pub fn roster_columns(&self, kind: RosterKind) -> Result<Vec<roster::RosterColumn>, AppError> {
        self.read(|conn| {
            let ctx = Context::load(conn)?;
            Ok(roster::columns(kind, &ctx.group_entry_label))
        })
    }

    /// 第三、四步：标准化并校验，给出预览。不写库。
    pub fn import_preview(&self, plan: &ImportPlan) -> Result<ImportPreview, AppError> {
        let normalized = normalize_plan(plan)?;
        self.read(|conn| {
            let checked = check_plan(conn, &normalized, plan)?;
            Ok(preview_of(&checked, &normalized))
        })
    }

    /// 第五步：确认写入。预览里还有错误时什么都不做；写入之前自动备份，任何一行写失败整个导入撤销。
    pub fn import_apply(&self, plan: &ImportPlan) -> Result<ImportResult, AppError> {
        let normalized = normalize_plan(plan)?;
        // 先只读地校验一遍：有错误就不做备份、不动数据
        self.read(|conn| {
            reject_errors(&check_plan(conn, &normalized, plan)?)?;
            Ok(())
        })?;
        let file_name = plan
            .path
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_default();
        let file_hash = file_hash(&plan.path)?;
        let (backup, outcome) =
            self.guarded_transaction(backup::PREFIX_BEFORE_IMPORT, |tx, ctx, safety| {
                // 写入之前在同一个连接里再校验一遍，保证写进去的就是预览里看到的
                let checked = check_plan(tx, &normalized, plan)?;
                reject_errors(&checked)?;
                let outcome = write::write_all(
                    tx,
                    ctx,
                    &checked.sheets,
                    &file_name,
                    &file_hash,
                    &self.operator,
                )?;
                self.audit(
                    tx,
                    codes::audit::IMPORT,
                    codes::entity::IMPORT,
                    &outcome.batch_id.to_string(),
                    format!(
                        "导入 {}：新增 {} 人、更新 {} 人、跳过 {} 人；导入前的数据备份在 {}",
                        file_name,
                        outcome.inserted,
                        outcome.updated,
                        outcome.skipped,
                        safety.display()
                    ),
                    "",
                )?;
                Ok(outcome)
            })?;
        Ok(ImportResult {
            backup,
            batch_id: outcome.batch_id,
            inserted: outcome.inserted,
            updated: outcome.updated,
            skipped: outcome.skipped,
        })
    }
}

/// 读文件并标准化安排里的每个工作表。不碰数据库，所以放在锁和事务的外面。
fn normalize_plan(plan: &ImportPlan) -> Result<Vec<Vec<normalize::ImportPerson>>, AppError> {
    plan.sheets
        .iter()
        .map(|sheet| {
            let raw = read::read_sheet(&plan.path, &sheet.sheet)?;
            Ok(normalize::normalize_sheet(&raw, sheet.kind, &sheet.keys()))
        })
        .collect()
}

/// 某张名册保存过的对应模板。
fn template_of(
    conn: &rusqlite::Connection,
    kind: RosterKind,
) -> Result<Option<HeaderTemplate>, AppError> {
    let stored = repo::system::setting(conn, &format!("{}{}", TEMPLATE_PREFIX, kind.code()))?;
    stored
        .map(|json| {
            serde_json::from_str(&json)
                .map_err(|err| AppError::message(format!("保存的导入模板读不出来：{err}")))
        })
        .transpose()
}

/// 在给定的连接上校验整个安排。
fn check_plan(
    conn: &rusqlite::Connection,
    normalized: &[Vec<normalize::ImportPerson>],
    plan: &ImportPlan,
) -> Result<Checked, AppError> {
    let ctx = Context::load(conn)?;
    let options = CheckOptions {
        add_missing: plan.add_missing,
        on_existing: plan.on_existing,
    };
    let mut state = CheckState::default();
    let sheets = normalized
        .iter()
        .map(|people| validate::check_sheet(conn, &ctx, people, options, &mut state))
        .collect::<Vec<_>>();
    // 这次导入要新增的档案和取值，去重后按单位、部门、职务、职级、取值的顺序列出
    let mut wanted: Vec<validate::Addition> = Vec::new();
    for person in sheets.iter().flatten() {
        for addition in &person.additions {
            if !wanted.iter().any(|found| found.key() == addition.key()) {
                wanted.push(addition.clone());
            }
        }
    }
    wanted.sort_by_key(validate::Addition::order);
    // 按类别数一遍：同一类的计到一起，顺序跟着清单
    let mut new_item_counts: Vec<(String, usize)> = Vec::new();
    for addition in &wanted {
        let kind = addition.kind_label(&ctx);
        match new_item_counts.iter_mut().find(|(found, _)| *found == kind) {
            Some((_, count)) => *count += 1,
            None => new_item_counts.push((kind, 1)),
        }
    }
    Ok(Checked {
        sheets,
        new_items: wanted.iter().map(|addition| addition.label(&ctx)).collect(),
        new_item_counts,
    })
}

/// 还有错误的行时拒绝导入。
fn reject_errors(checked: &Checked) -> Result<(), AppError> {
    let rows = checked
        .sheets
        .iter()
        .flatten()
        .filter(|person| !person.errors.is_empty())
        .count();
    match rows {
        0 => Ok(()),
        _ => Err(AppError::message(format!(
            "还有 {rows} 行有问题没有解决，解决之后才能导入"
        ))),
    }
}

/// 把校验结果变成界面上的预览。
fn preview_of(checked: &Checked, normalized: &[Vec<normalize::ImportPerson>]) -> ImportPreview {
    let rows: Vec<PreviewRow> = checked
        .sheets
        .iter()
        .zip(normalized)
        .flat_map(|(people, source)| people.iter().zip(source))
        .map(|(person, source)| PreviewRow {
            sheet: person.sheet.clone(),
            row_no: person.row_no,
            name: person.input.name.clone(),
            employee_no: person.input.employee_no.clone(),
            action: person.action,
            errors: string_pairs(&person.errors),
            warnings: string_pairs(&person.warnings),
            outline: outline_of(person, source),
        })
        .collect();
    ImportPreview {
        will_insert: rows
            .iter()
            .filter(|row| row.action == RowAction::Insert)
            .count(),
        will_update: rows
            .iter()
            .filter(|row| row.action == RowAction::Update)
            .count(),
        will_skip: rows
            .iter()
            .filter(|row| row.action == RowAction::Skip)
            .count(),
        error_rows: rows.iter().filter(|row| !row.errors.is_empty()).count(),
        new_items: checked.new_items.clone(),
        new_item_counts: checked.new_item_counts.clone(),
        rows,
    }
}

/// 这一行将导入的内容概要。
fn outline_of(person: &CheckedPerson, source: &normalize::ImportPerson) -> String {
    let text = |key: &str| source.value(key).trim().to_string();
    let mut outline: Vec<String> = [
        text("status"),
        text("department"),
        text("position"),
        source.text.grade.code.clone(),
    ]
    .into_iter()
    .filter(|part| !part.is_empty())
    .collect();
    match person.records.contracts.len() {
        0 => {}
        count => outline.push(format!("合同 {count} 份")),
    }
    outline.join(" · ")
}

fn string_pairs(problems: &[(&str, String)]) -> Vec<(String, String)> {
    problems
        .iter()
        .map(|(field, message)| (field.to_string(), message.clone()))
        .collect()
}

/// 文件内容的指纹：用来认出"同一个文件又导了一次"。用的是标准库的哈希，不保证跨程序版本一样。
fn file_hash(path: &Path) -> Result<String, AppError> {
    let bytes = std::fs::read(path)
        .map_err(|err| AppError::message(format!("读不了文件（{}）：{err}", path.display())))?;
    let mut hasher = DefaultHasher::new();
    bytes.hash(&mut hasher);
    Ok(format!("{:016x}", hasher.finish()))
}
