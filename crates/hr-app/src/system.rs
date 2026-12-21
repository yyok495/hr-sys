//! 系统管理：系统参数、界面设置（含名册的"我的视图"）、操作日志、备份与恢复、月末人数快照。
//!
//! 改参数、备份、恢复都记操作日志。导入、合并、恢复会一次改动很多记录，做之前自动把现在的数据
//! 备份一份（[`HrService::guarded_transaction`]），备份没做成就不往下做（规范第 1 节）。

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use hr_domain::civil::Date;
use hr_domain::dates::YearMonth;
use hr_domain::model::codes;
use hr_domain::model::{AuditEntry, HeadcountRow, Parameter};
use hr_domain::params;
use hr_storage::Storage;
use hr_storage::backup;
use hr_storage::data_dir;
use hr_storage::repo;
use rusqlite::Transaction;
use serde::{Deserialize, Serialize};

use crate::error::AppError;
use crate::model::{BackupInfo, ParameterView};
use crate::service::{Context, HrService};

const ENTITY_BACKUP: &str = "backup";
/// 名册"我的视图"的设置键前缀，后面接名册编码。
const VIEW_PREFIX: &str = "view.roster.";

/// 一张名册的"我的视图"：显示哪些列、按什么顺序、每列多宽。
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct RosterView {
    /// 显示的列（列的键），按显示顺序。空表示还没保存过视图，按名册的全部列显示。
    pub columns: Vec<String>,
    /// 每一列的宽度（像素）；没记的用默认宽度。
    #[serde(default)]
    pub widths: BTreeMap<String, f64>,
}

/// 备份目录：参数里设了就用设的，否则是数据目录下的 `backups`。
fn backup_dir(ctx: &Context, data_dir: &Path) -> PathBuf {
    let configured = ctx.value("backup.dir");
    let trimmed = configured.trim();
    let configured: Option<PathBuf> = (!trimmed.is_empty()).then(|| PathBuf::from(trimmed));
    data_dir::backup_dir(configured.as_deref(), data_dir)
}

impl HrService {
    // --- 系统参数 -----------------------------------------------------------

    /// 全部系统参数，按登记的顺序；没设置过的带着默认值。
    pub fn parameters(&self) -> Result<Vec<ParameterView>, AppError> {
        self.read(|conn| {
            let stored: BTreeMap<String, Parameter> = repo::system::parameters(conn)?
                .into_iter()
                .map(|parameter| (parameter.key.clone(), parameter))
                .collect();
            Ok(params::PARAMS
                .iter()
                .map(|spec| {
                    let setting = stored.get(spec.key);
                    let default = params::default_value(spec.key).unwrap_or_default();
                    ParameterView {
                        key: spec.key.to_string(),
                        label: spec.label.to_string(),
                        description: spec.description.to_string(),
                        group: spec.group.to_string(),
                        kind: &spec.kind,
                        value: setting
                            .map_or(default, |parameter| parameter.value.as_str())
                            .to_string(),
                        default: default.to_string(),
                        customized: setting.is_some(),
                        note: setting.map_or(String::new(), |parameter| parameter.note.clone()),
                    }
                })
                .collect())
        })
    }

    /// 修改一个系统参数并记日志。值先按参数的种类校验（领域层），不合法时不保存。
    pub fn set_parameter(
        &self,
        key: &str,
        value: &str,
        effective_from: Option<Date>,
        note: &str,
    ) -> Result<(), AppError> {
        let value = value.trim();
        params::validate_value(key, value)?;
        let label = params::spec(key).map_or(key, |spec| spec.label);
        let previous = self.read(|conn| {
            Ok(repo::system::parameter(conn, key)?.map(|parameter| parameter.value))
        })?;
        let changed = previous.as_deref() != Some(value);
        self.transaction(|tx| {
            repo::system::set_parameter(
                tx,
                key,
                value,
                effective_from,
                note.trim(),
                &hr_domain::clock::now_text(),
                &self.operator,
            )?;
            if changed {
                self.audit(
                    tx,
                    codes::audit::PARAMETER,
                    codes::entity::PARAMETER,
                    key,
                    format!("修改系统参数「{label}」"),
                    "",
                )?;
            }
            Ok(())
        })
    }

    /// 把一个系统参数恢复成默认值并记日志。
    pub fn reset_parameter(&self, key: &str) -> Result<(), AppError> {
        if params::spec(key).is_none() {
            return Err(AppError::message(format!("没有名为「{key}」的系统参数")));
        }
        let label = params::spec(key).map_or(key, |spec| spec.label);
        self.transaction(|tx| {
            repo::system::clear_parameter(tx, key)?;
            self.audit(
                tx,
                codes::audit::PARAMETER,
                codes::entity::PARAMETER,
                key,
                format!("把系统参数「{label}」恢复成默认值"),
                "",
            )
        })
    }

    // --- 界面设置 -----------------------------------------------------------

    /// 取一条界面设置（JSON 文本）；没有时是 `None`。
    pub fn setting(&self, key: &str) -> Result<Option<String>, AppError> {
        self.read(|conn| Ok(repo::system::setting(conn, key)?))
    }

    /// 保存一条界面设置（JSON 文本）。设置随备份一起保存，不记操作日志。
    pub fn set_setting(&self, key: &str, value_json: &str) -> Result<(), AppError> {
        self.transaction(|tx| {
            Ok(repo::system::set_setting(
                tx,
                key,
                value_json,
                &hr_domain::clock::now_text(),
            )?)
        })
    }

    /// 某张名册的"我的视图"；没保存过时是 `None`。
    pub fn roster_view(
        &self,
        kind: hr_domain::model::RosterKind,
    ) -> Result<Option<RosterView>, AppError> {
        let stored = self.setting(&format!("{}{}", VIEW_PREFIX, kind.code()))?;
        stored
            .map(|json| {
                serde_json::from_str(&json)
                    .map_err(|err| AppError::message(format!("保存的视图读不出来：{err}")))
            })
            .transpose()
    }

    /// 保存某张名册的"我的视图"。
    pub fn save_roster_view(
        &self,
        kind: hr_domain::model::RosterKind,
        view: &RosterView,
    ) -> Result<(), AppError> {
        let json = serde_json::to_string(view)
            .map_err(|err| AppError::message(format!("视图保存失败：{err}")))?;
        self.set_setting(&format!("{}{}", VIEW_PREFIX, kind.code()), &json)
    }

    // --- 操作日志 -----------------------------------------------------------

    /// 操作日志，新的在前。`before_id` 是上一页最后一条的编号，第一次取传 `None`。
    pub fn audit_log(
        &self,
        before_id: Option<i64>,
        limit: u32,
    ) -> Result<Vec<AuditEntry>, AppError> {
        self.read(|conn| Ok(repo::system::audit_log(conn, before_id, limit)?))
    }

    /// 操作类型的名称：编码 → 名称，给日志页翻译用。
    pub fn action_names(&self) -> Result<Vec<(String, String)>, AppError> {
        self.read(|conn| {
            let ctx = Context::load(conn)?;
            Ok(ctx.names.options(codes::dict::AUDIT_ACTION))
        })
    }

    // --- 导入记录 -----------------------------------------------------------

    /// 全部导入批次，新的在前。
    pub fn import_batches(&self) -> Result<Vec<hr_domain::model::ImportBatch>, AppError> {
        self.read(|conn| Ok(repo::system::import_batches(conn)?))
    }

    /// 某个批次导入的每一行的原始值，按 Excel 里的行号排列。
    pub fn import_rows(&self, batch_id: i64) -> Result<Vec<hr_domain::model::ImportRow>, AppError> {
        self.read(|conn| Ok(repo::system::import_rows(conn, batch_id)?))
    }

    // --- 备份与恢复 ---------------------------------------------------------

    /// 备份目录现在的位置。
    pub fn backup_directory(&self) -> Result<PathBuf, AppError> {
        self.read(|conn| {
            let ctx = Context::load(conn)?;
            Ok(backup_dir(&ctx, &self.data_dir))
        })
    }

    /// 备份目录里的全部备份，新的在前。
    pub fn backups(&self) -> Result<Vec<BackupInfo>, AppError> {
        self.read(|conn| {
            let ctx = Context::load(conn)?;
            Ok(backup::list(&backup_dir(&ctx, &self.data_dir))?
                .iter()
                .map(BackupInfo::from)
                .collect())
        })
    }

    /// 立即做一次手动备份。`dir` 是 `None` 时放到备份目录。手动备份不会被程序自动删掉。
    pub fn backup_now(&self, dir: Option<&Path>) -> Result<PathBuf, AppError> {
        let target = {
            let storage = self.lock_storage()?;
            let dir = match dir {
                Some(dir) => dir.to_path_buf(),
                None => backup_dir(&Context::load(storage.connection())?, &self.data_dir),
            };
            storage.backup_to(&dir, &hr_domain::clock::now_text())?
        };
        self.transaction(|tx| {
            self.audit(
                tx,
                codes::audit::BACKUP,
                ENTITY_BACKUP,
                "",
                format!("手动备份：{}", target.display()),
                "",
            )
        })?;
        Ok(target)
    }

    /// 退出程序时做的备份：使用者在退出的询问里选了"备份并退出"才做（使用者 2026-12-19 的要求，
    /// 取代了以前每次启动自动备份）。放到备份目录，和迁移前、恢复前的备份一起按保留份数轮转；
    /// 手动备份不参与轮转。
    pub fn backup_on_exit(&self) -> Result<PathBuf, AppError> {
        let target = {
            let storage = self.lock_storage()?;
            let ctx = Context::load(storage.connection())?;
            let keep: u32 = ctx.value("backup.keep").trim().parse().unwrap_or(10);
            storage.backup_rotating(
                &backup_dir(&ctx, &self.data_dir),
                backup::PREFIX_EXIT,
                &hr_domain::clock::now_text(),
                keep,
            )?
        };
        self.transaction(|tx| {
            self.audit(
                tx,
                codes::audit::BACKUP,
                ENTITY_BACKUP,
                "",
                format!("退出时备份：{}", target.display()),
                "",
            )
        })?;
        Ok(target)
    }

    /// 用一个备份文件覆盖当前的数据，返回恢复前自动做的那份备份的位置。
    ///
    /// 恢复是不可逆的：先把现在的数据备份一份，这一步没做成就不恢复。备份是更新版本的程序
    /// 做的时拒绝；是旧版本时，恢复后更新到当前版本。
    pub fn restore_backup(&self, path: &Path) -> Result<PathBuf, AppError> {
        let mut storage = self.lock_storage()?;
        let ctx = Context::load(storage.connection())?;
        let at = hr_domain::clock::now_text();
        let safety = storage.backup_as(
            &backup_dir(&ctx, &self.data_dir),
            backup::PREFIX_BEFORE_RESTORE,
            &at,
        )?;
        storage.restore(path)?;
        drop(storage);
        self.transaction(|tx| {
            self.audit(
                tx,
                codes::audit::RESTORE,
                ENTITY_BACKUP,
                "",
                format!(
                    "用备份 {} 恢复了数据；恢复之前的数据另存为 {}",
                    path.display(),
                    safety.display()
                ),
                "",
            )
        })?;
        Ok(safety)
    }

    /// 导入、合并这类一次改动很多记录的操作前的准备：先自动备份，再开事务。
    ///
    /// 备份没做成时直接报错，不做后面的改动。`work` 在事务里执行，同时拿到备份的位置，
    /// 可以写进日志里。
    pub(crate) fn guarded_transaction<T>(
        &self,
        prefix: &str,
        work: impl FnOnce(&Transaction<'_>, &Context, &Path) -> Result<T, AppError>,
    ) -> Result<(PathBuf, T), AppError> {
        let mut storage = self.lock_storage()?;
        let ctx = Context::load(storage.connection())?;
        let safety = storage.backup_as(
            &backup_dir(&ctx, &self.data_dir),
            prefix,
            &hr_domain::clock::now_text(),
        )?;
        let tx = storage.transaction()?;
        let result = work(&tx, &ctx, &safety)?;
        tx.commit()?;
        Ok((safety, result))
    }

    // --- 月末人数快照 -------------------------------------------------------

    /// 某个月的人数快照（按单位、部门、类别、在岗状态分组）。
    pub fn headcount_snapshot(&self, period: YearMonth) -> Result<Vec<HeadcountRow>, AppError> {
        self.read(|conn| Ok(repo::system::headcount(conn, &period)?))
    }

    /// 保存某个月的月末人数快照：在那个月月末之前进本公司、月末之后才离开的人，按现在的状态计数。
    /// 同一个月已有的快照被替换。返回快照的行数。
    pub fn snapshot_headcount(&self, period: YearMonth) -> Result<usize, AppError> {
        self.transaction(|tx| {
            let rows = headcount_rows(tx, period)?;
            repo::system::save_headcount(tx, &period, &rows, &hr_domain::clock::now_text())?;
            Ok(rows.len())
        })
    }
}

/// 人数快照的分组：单位、部门、类别、在岗状态。
type CountKey = (Option<i64>, Option<i64>, Option<String>, String);

/// 算出某个月月末的人数。
fn headcount_rows(
    conn: &rusqlite::Connection,
    period: YearMonth,
) -> Result<Vec<HeadcountRow>, AppError> {
    // 算不出月末的月份直接给空结果，不去猜
    let Some(month_end) = period.last_day() else {
        return Ok(Vec::new());
    };
    let mut counts: BTreeMap<CountKey, i64> = BTreeMap::new();
    for employee in repo::employee::employees(conn, &repo::employee::EmployeeQuery::default())? {
        let input = &employee.input;
        // 那个月月末在不在职：最初入职要在月末之前；月末之前离开过的话，要看月末之前有没有复职回来
        // （判断办法是领域层的 `employment::employed_on`，复职的人"进入本公司时间"是最近一次入职，
        //   所以这里用最初入职日期）
        let leaves: Vec<hr_domain::civil::Date> =
            repo::records::live_departures(conn, employee.id)?
                .into_iter()
                .map(|departure| departure.leave_date)
                .collect();
        let rehires = repo::records::rehire_dates(conn, employee.id)?;
        let employed = hr_domain::employment::employed_on(
            month_end,
            input.first_entry_date.or(input.company_entry_date),
            &leaves,
            &rehires,
        );
        if !employed {
            continue;
        }
        *counts
            .entry((
                input.unit_id.map(|id| id.0),
                input.department_id.map(|id| id.0),
                input.category_code.clone(),
                input.employment_status.clone(),
            ))
            .or_default() += 1;
    }
    Ok(counts
        .into_iter()
        .map(
            |((unit, department, category, status), headcount)| HeadcountRow {
                period: period.display(),
                unit_id: unit.map(hr_domain::model::UnitId),
                department_id: department.map(hr_domain::model::DepartmentId),
                category_code: category,
                employment_status: status,
                headcount,
            },
        )
        .collect())
}

/// 程序启动时补人数快照：上个月还没有快照就补一份。返回有没有补。
pub(crate) fn snapshot_last_month(storage: &mut Storage, at: &str, today: Date) -> bool {
    let Some(last) = YearMonth::of(today).previous() else {
        return false;
    };
    let Ok(existing) = repo::system::headcount(storage.connection(), &last) else {
        return false;
    };
    if !existing.is_empty() {
        return false;
    }
    let Ok(rows) = headcount_rows(storage.connection(), last) else {
        return false;
    };
    repo::system::save_headcount(storage.connection(), &last, &rows, at).is_ok()
}
