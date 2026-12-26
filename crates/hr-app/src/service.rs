//! 服务层：界面通过 [`HrService`] 取数、办业务。
//!
//! 数据在 SQLite 里（`hr-storage`）。每个用例自己做三件事：取出需要的数据、调用 `hr-domain`
//! 的规则、把结果写回去并记操作日志；涉及业务口径的计算都不在这里写。几个用例共用的东西
//! （名称翻译、当前生效的参数）放在 [`Context`] 里，一次读出来。
//!
//! 具体的用例按业务分在几个文件里，都是 `impl HrService`：组织与字典（`catalog`）、
//! 员工档案（`employees`）、从表（`records`）、状态变动（`status`）、到期提醒（`reminders`）、
//! 花名册（`rosters`）、导入（`import`）、系统管理（`system`）。

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};

use hr_domain::civil::Date;
use hr_domain::dates::YearMonth;
use hr_domain::mask::MaskRules;
use hr_domain::model::codes;
use hr_domain::model::{
    AuditEntry, ChangeFields, Contract, Department, DictItem, EarlyRetirement, Education,
    EmploymentChange, JobGrade, Qualification,
};
use hr_domain::params;
use hr_domain::roster::{RetirementRule, RosterContext, RosterRules};
use hr_domain::status_flow::TransitionTable;
use hr_domain::tenure::TenureCutoff;
use hr_storage::data_dir;
use hr_storage::repo;
use hr_storage::{OpenOptions, OpenReport, Storage};
use rusqlite::Transaction;

pub use crate::error::AppError;

/// 启动时打开数据的情况。
#[derive(Debug, Clone)]
pub struct Startup {
    /// 数据放在哪里、有没有退到备用位置。
    pub location: data_dir::DataLocation,
    /// 打开数据库时的情况（做了备份、迁移了结构、有没有要提醒的事）。
    pub report: OpenReport,
}

impl Startup {
    /// 启动后应该让使用者知道的事，一条一句：数据换到了备用位置、结构升级了（升级前做了备份）。
    ///
    /// 平时启动不再自动备份（备份改成了退出时先问、同意再做），所以这里没有"已自动备份"的通知。
    pub fn notices(&self) -> Vec<String> {
        let mut notices = Vec::new();
        if self.location.fell_back {
            notices.push(format!(
                "程序旁边的位置写不进去，数据改放在：{}",
                self.location.dir.display()
            ));
        }
        if !self.report.migrated.is_empty() {
            notices.push(format!(
                "数据结构已更新到本程序的版本（迁移 {}）",
                self.report
                    .migrated
                    .iter()
                    .map(i64::to_string)
                    .collect::<Vec<_>>()
                    .join("、")
            ));
            if let Some(backup) = &self.report.backup {
                notices.push(format!("更新之前的数据已自动备份：{}", backup.display()));
            }
        }
        notices.extend(self.report.warnings.iter().cloned());
        notices
    }
}

/// 取数的唯一入口。界面拿到的是 `Arc<HrService>`，在后台线程里也可以用。
pub struct HrService {
    storage: Arc<Mutex<Storage>>,
    pub(crate) data_dir: PathBuf,
    /// 操作人：Windows 的登录用户名（使用者 2026-12-19 确认第一版不设启动密码）。
    pub(crate) operator: String,
    /// 打开数据库时的情况，界面启动后提示用。
    report: OpenReport,
}

/// 当前登录的 Windows 用户名；取不到时记作"未知用户"。
pub fn windows_user() -> String {
    std::env::var("USERNAME")
        .ok()
        .map(|name| name.trim().to_string())
        .filter(|name| !name.is_empty())
        .unwrap_or_else(|| "未知用户".to_string())
}

/// 一次查询用得到的环境：名称翻译表和当前生效的参数。
pub(crate) struct Context {
    pub names: Names,
    pub mask: MaskRules,
    pub tenure_cutoff: TenureCutoff,
    pub contract_days: Vec<i64>,
    pub qualification_days: Vec<i64>,
    pub retirement_days: Vec<i64>,
    pub retirement_rules: Vec<RetirementRule>,
    /// 延迟退休政策的起始年月。
    pub policy_start: YearMonth,
    /// 内退名册"距离退休时间"按改革前的法定年龄算。
    pub retirement_age_original: bool,
    pub transitions: TransitionTable,
    pub company: String,
    pub company_short: String,
    pub group_entry_label: String,
    pub today: Date,
    /// 使用者设置过的系统参数（没有设置的走默认值）。
    stored: HashMap<String, String>,
}

/// 编码到名称的翻译表。
#[derive(Debug, Clone, Default)]
pub(crate) struct Names {
    dicts: HashMap<(String, String), DictItem>,
    type_names: HashMap<String, String>,
    units: HashMap<i64, String>,
    /// 单位的编号，按排序值。
    unit_order: Vec<i64>,
    departments: HashMap<i64, Department>,
    positions: HashMap<i64, String>,
    grades: HashMap<i64, JobGrade>,
}

impl Names {
    fn load(conn: &rusqlite::Connection) -> Result<Self, AppError> {
        let dicts = repo::dict::all_dict_items(conn)?
            .into_iter()
            .map(|item| ((item.type_code.clone(), item.code.clone()), item))
            .collect::<HashMap<_, _>>();
        let type_names = repo::dict::dict_types(conn)?
            .into_iter()
            .map(|kind| (kind.code, kind.name))
            .collect();
        let units = repo::org::units(conn)?;
        let unit_order = units.iter().map(|unit| unit.id.0).collect();
        Ok(Self {
            type_names,
            unit_order,
            dicts,
            units: units
                .into_iter()
                .map(|unit| (unit.id.0, unit.name))
                .collect(),
            departments: repo::org::departments(conn, None)?
                .into_iter()
                .map(|department| (department.id.0, department))
                .collect(),
            positions: repo::org::positions(conn)?
                .into_iter()
                .map(|position| (position.id.0, position.name))
                .collect(),
            grades: repo::org::job_grades(conn)?
                .into_iter()
                .map(|grade| (grade.id.0, grade))
                .collect(),
        })
    }

    /// 字典类型的名称（如「人员类别」）；找不到时原样返回编码。
    pub(crate) fn type_name(&self, type_code: &str) -> String {
        self.type_names
            .get(type_code)
            .cloned()
            .unwrap_or_else(|| type_code.to_string())
    }

    /// 单位的编号，按排序值。
    pub(crate) fn unit_ids(&self) -> &[i64] {
        &self.unit_order
    }

    /// 字典取值的名称；找不到时原样返回编码。
    pub(crate) fn dict(&self, type_code: &str, code: &str) -> String {
        if code.is_empty() {
            return String::new();
        }
        self.dicts
            .get(&(type_code.to_string(), code.to_string()))
            .map_or_else(|| code.to_string(), |item| item.name.clone())
    }

    /// 某种字典的全部取值（含停用的），按排序值。
    pub(crate) fn items(&self, type_code: &str) -> Vec<&DictItem> {
        let mut items: Vec<&DictItem> = self
            .dicts
            .iter()
            .filter(|((kind, _), _)| kind == type_code)
            .map(|(_, item)| item)
            .collect();
        items.sort_by(|a, b| (a.sort_order, &a.code).cmp(&(b.sort_order, &b.code)));
        items
    }

    /// 某种字典里启用的取值：编码和名称，给下拉框用。
    pub(crate) fn options(&self, type_code: &str) -> Vec<(String, String)> {
        self.items(type_code)
            .into_iter()
            .filter(|item| item.enabled)
            .map(|item| (item.code.clone(), item.name.clone()))
            .collect()
    }

    /// 按名称反查取值编码（导入时用）；没有这个名称时返回 `None`。
    pub(crate) fn code_of(&self, type_code: &str, name: &str) -> Option<String> {
        let name = name.trim();
        self.items(type_code)
            .into_iter()
            .find(|item| item.name.trim() == name || item.code == name)
            .map(|item| item.code.clone())
    }

    pub(crate) fn unit_name(&self, id: Option<hr_domain::model::UnitId>) -> String {
        id.and_then(|id| self.units.get(&id.0).cloned())
            .unwrap_or_default()
    }

    pub(crate) fn department_name(&self, id: Option<hr_domain::model::DepartmentId>) -> String {
        id.and_then(|id| self.departments.get(&id.0))
            .map(|department| department.name.clone())
            .unwrap_or_default()
    }

    /// 部门的排序值，列表按它排；没有部门的排在最后。
    pub(crate) fn department_order(&self, id: Option<hr_domain::model::DepartmentId>) -> u32 {
        id.and_then(|id| self.departments.get(&id.0))
            .map_or(u32::MAX, |department| department.sort_order)
    }

    pub(crate) fn position_name(&self, id: Option<hr_domain::model::PositionId>) -> String {
        id.and_then(|id| self.positions.get(&id.0).cloned())
            .unwrap_or_default()
    }

    /// 职级的档案（编码、通道）。
    pub(crate) fn grade(&self, id: hr_domain::model::JobGradeId) -> Option<&JobGrade> {
        self.grades.get(&id.0)
    }

    /// 按编码找职级，不分大小写。
    pub(crate) fn grade_by_code(&self, code: &str) -> Option<hr_domain::model::JobGradeId> {
        let wanted = code.trim().to_ascii_lowercase();
        self.grades
            .values()
            .find(|grade| grade.code.trim().to_ascii_lowercase() == wanted)
            .map(|grade| grade.id)
    }

    /// 按名称找部门：先在 `unit` 里找，找不到再到别的单位里找。名称两边的空白不算。
    pub(crate) fn department_by_name(
        &self,
        unit: Option<hr_domain::model::UnitId>,
        name: &str,
    ) -> Option<hr_domain::model::DepartmentId> {
        let wanted = name.trim();
        let mut found: Vec<&Department> = self
            .departments
            .values()
            .filter(|department| department.name.trim() == wanted)
            .collect();
        // 本单位的排前面，再按排序值；HashMap 的遍历顺序不定，所以要排一下
        found.sort_by_key(|department| {
            (
                Some(department.unit_id) != unit,
                department.sort_order,
                department.id.0,
            )
        });
        found.first().map(|department| department.id)
    }

    /// 按名称找职务。
    pub(crate) fn position_by_name(&self, name: &str) -> Option<hr_domain::model::PositionId> {
        let wanted = name.trim();
        self.positions
            .iter()
            .find(|(_, position)| position.trim() == wanted)
            .map(|(id, _)| hr_domain::model::PositionId(*id))
    }

    /// 职级的显示文字：`R7（管理）`。
    pub(crate) fn grade_name(&self, id: Option<hr_domain::model::JobGradeId>) -> String {
        let Some(grade) = id.and_then(|id| self.grades.get(&id.0)) else {
            return String::new();
        };
        match grade.track.as_deref() {
            Some(track) if !track.is_empty() => {
                format!(
                    "{}（{}）",
                    grade.code,
                    self.dict(codes::dict::JOB_TRACK, track)
                )
            }
            _ => grade.code.clone(),
        }
    }
}

impl RosterContext for Context {
    fn dict_name(&self, type_code: &str, code: &str) -> String {
        self.names.dict(type_code, code)
    }

    /// 学历的高低用它在字典里的排序值：越靠前越高。
    fn level_rank(&self, level_code: &str) -> Option<u32> {
        self.names
            .dicts
            .get(&(
                codes::dict::EDUCATION_LEVEL.to_string(),
                level_code.to_string(),
            ))
            .map(|item| item.sort_order)
    }
}

impl Context {
    /// 从库里读出名称表和当前生效的参数。
    pub(crate) fn load(conn: &rusqlite::Connection) -> Result<Self, AppError> {
        let names = Names::load(conn)?;
        let stored: HashMap<String, String> = repo::system::parameters(conn)?
            .into_iter()
            .map(|p| (p.key, p.value))
            .collect();
        let value = |key: &str| -> String {
            params::effective_value(key, stored.get(key).map(String::as_str))
                .unwrap_or_default()
                .to_string()
        };
        let mask = params::parse_mask_rules(&value("mask.rules"));
        let tenure_cutoff = TenureCutoff::parse(&value("tenure.cutoff")).unwrap_or_default();
        let contract_days = params::parse_integer_list(&value("reminder.contract_days"))?;
        let qualification_days = params::parse_integer_list(&value("reminder.qualification_days"))?;
        let retirement_days = params::parse_integer_list(&value("reminder.retirement_days"))?;
        let retirement_rules = params::parse_retirement_rules(&value("retirement.age_table"));
        // 写错的值在校验时就被拦下了，走到这里的一定是默认值或合法值；万一是脏数据按默认值算
        let policy_start = hr_domain::dates::YearMonth::parse(&value("retirement.policy_start"))
            .unwrap_or(hr_domain::retirement::CURRENT_POLICY_START);
        let retirement_age_original = value("roster.retirement_age_basis") == "original";
        let transitions = params::parse_transitions(&value("status_flow.transitions"));
        let company = value("company.name");
        let company_short = value("company.short_name");
        let group_entry_label = value("label.group_entry");
        Ok(Self {
            names,
            mask,
            tenure_cutoff,
            contract_days,
            qualification_days,
            retirement_days,
            retirement_rules,
            policy_start,
            retirement_age_original,
            transitions,
            company,
            company_short,
            group_entry_label,
            today: hr_domain::clock::today(),
            stored,
        })
    }

    /// 一个系统参数此刻生效的值：使用者设过的值，否则是默认值；没有登记过的键是空串。
    pub(crate) fn value(&self, key: &str) -> String {
        params::effective_value(key, self.stored.get(key).map(String::as_str))
            .unwrap_or_default()
            .to_string()
    }

    /// 名册口径：按「在岗状态」字典上的属性来。
    pub(crate) fn roster_rules(&self) -> RosterRules {
        RosterRules::from_dict_items(
            &self
                .names
                .items(codes::dict::EMPLOYMENT_STATUS)
                .into_iter()
                .cloned()
                .collect::<Vec<_>>(),
        )
    }
}

impl HrService {
    /// 打开（第一次是新建）数据目录里的数据库，把它更新到本程序的结构版本，首次启动预置字典。
    pub fn open(
        data_dir: impl Into<PathBuf>,
        operator: impl Into<String>,
    ) -> Result<(Arc<Self>, OpenReport), AppError> {
        let data_dir = data_dir.into();
        let now = hr_domain::clock::now_text();
        let keep = hr_storage::peek_parameter(
            &data_dir.join(hr_storage::data_dir::DB_FILE),
            "backup.keep",
        )?
        .and_then(|value| value.trim().parse::<u32>().ok())
        .unwrap_or(10);
        let mut options = OpenOptions::new(data_dir.clone(), now);
        options.backup_keep = keep;
        Self::open_with(options, operator)
    }

    /// 用给定的打开设置建服务（测试里用固定的时间）。
    pub fn open_with(
        options: OpenOptions,
        operator: impl Into<String>,
    ) -> Result<(Arc<Self>, OpenReport), AppError> {
        let data_dir = options.data_dir.clone();
        let at = options.now.clone();
        let operator = operator.into();
        let (mut storage, report) = Storage::open(&options)?;
        crate::seed::apply(&mut storage, &at, &operator)?;
        // 程序后来新增的预置取值（新状态、新变动类型、二期的三种字典和五种操作类型）按编码补齐；
        // 库里已有的不动
        crate::seed::top_up(&mut storage, &at, &operator)?;
        // 二期的预置工资项目（二期开发方案 3.4）也按编码补齐；已有的项目一律不动，
        // 见 crate::seed::top_up_pay_items
        crate::seed::top_up_pay_items(&mut storage, &at, &operator)?;
        // 上个月的月末人数还没有快照时补一份；补不成不影响使用
        let _ = crate::system::snapshot_last_month(&mut storage, &at, hr_domain::clock::today());
        Ok((
            Arc::new(Self {
                storage: Arc::new(Mutex::new(storage)),
                data_dir,
                operator,
                report: report.clone(),
            }),
            report,
        ))
    }

    /// 建一个带编造示例数据的服务：单元测试和界面测试专用，正式运行不用。
    pub fn with_sample(
        data_dir: impl Into<PathBuf>,
        operator: impl Into<String>,
    ) -> Result<(Arc<Self>, OpenReport), AppError> {
        let (service, report) = Self::open(data_dir, operator)?;
        let mut storage = service.lock_storage()?;
        crate::sample::populate(&mut storage, "2026-12-01 09:00:00", "示例用户")?;
        drop(storage);
        Ok((service, report))
    }

    /// 给已有的数据补示例数据里还没有的人（演示版、测试用的库要加人时用）：先把现在的数据备份一份
    /// （放在备份目录，`before-import-` 开头，导入、恢复之前做的那一种），再按工号把缺的示例员工
    /// 补进去，最后在操作日志里记一笔。库里已有的人、照片、设置一律不动，见 [`crate::sample::top_up`]。
    /// 返回补了谁、填了哪些参数，和备份文件的位置。
    pub fn top_up_sample(&self) -> Result<(crate::sample::TopUp, PathBuf), AppError> {
        let backup_dir = self.backup_directory()?;
        let (result, backup) = {
            let mut storage = self.lock_storage()?;
            let at = hr_domain::clock::now_text();
            let backup =
                storage.backup_as(&backup_dir, hr_storage::backup::PREFIX_BEFORE_IMPORT, &at)?;
            let result = crate::sample::top_up(&mut storage, &at, &self.operator)?;
            (result, backup)
        };
        if !result.added.is_empty() {
            self.transaction(|tx| {
                self.audit(
                    tx,
                    codes::audit::IMPORT,
                    codes::entity::EMPLOYEE,
                    "",
                    format!(
                        "补入示例员工 {} 人：{}",
                        result.added.len(),
                        result.added.join("、")
                    ),
                    "",
                )
            })?;
        }
        Ok((result, backup))
    }

    /// 启动程序时打开数据：数据目录按 `hr-storage` 的规则决定（环境变量 → 程序旁的 `data`
    /// → `%LOCALAPPDATA%`），然后打开数据库、更新结构、预置字典。
    pub fn open_default() -> Result<(Arc<Self>, Startup), AppError> {
        let location = data_dir::from_environment()?;
        let (service, report) = Self::open(&location.dir, windows_user())?;
        Ok((service, Startup { location, report }))
    }

    /// 拿到存储层的锁。锁被占用说明上一次操作出了意外，提示重试而不是悄悄继续。
    pub(crate) fn lock_storage(&self) -> Result<MutexGuard<'_, Storage>, AppError> {
        self.storage
            .lock()
            .map_err(|_| AppError::message("数据正被另一个操作占用，请关掉程序重新打开"))
    }

    /// 在一个事务里做几步写入：全部成功才提交，任何一步出错全部撤销。
    pub(crate) fn transaction<T>(
        &self,
        work: impl FnOnce(&Transaction<'_>) -> Result<T, AppError>,
    ) -> Result<T, AppError> {
        let mut storage = self.lock_storage()?;
        let tx = storage.transaction()?;
        let result = work(&tx)?;
        tx.commit()?;
        Ok(result)
    }

    /// 只读地取一次数。
    pub(crate) fn read<T>(
        &self,
        work: impl FnOnce(&rusqlite::Connection) -> Result<T, AppError>,
    ) -> Result<T, AppError> {
        let storage = self.lock_storage()?;
        work(storage.connection())
    }

    /// 记一条操作日志（在调用方的事务里）。日志里不放敏感值。
    pub(crate) fn audit(
        &self,
        conn: &rusqlite::Connection,
        action: &str,
        entity_type: &str,
        entity_id: &str,
        summary: impl Into<String>,
        changed_fields: &str,
    ) -> Result<(), AppError> {
        repo::system::add_audit(
            conn,
            &AuditEntry {
                id: 0,
                acted_at: hr_domain::clock::now_text(),
                actor: self.operator.clone(),
                action: action.to_string(),
                entity_type: entity_type.to_string(),
                entity_id: entity_id.to_string(),
                summary: summary.into(),
                changed_fields: changed_fields.to_string(),
            },
        )?;
        Ok(())
    }

    /// 操作人。
    pub fn operator(&self) -> &str {
        &self.operator
    }

    /// 数据目录。
    pub fn data_dir(&self) -> &Path {
        &self.data_dir
    }

    /// 数据库文件的位置。
    pub fn database_path(&self) -> PathBuf {
        self.data_dir.join(hr_storage::data_dir::DB_FILE)
    }

    /// 打开数据库时的情况（有没有做备份、有没有迁移）。
    pub fn open_report(&self) -> &OpenReport {
        &self.report
    }
}

/// 检查一个字典编码确实在字典里；不在就记一条字段问题。空值不检查（必填由别的规则管）。
pub(crate) fn check_dict(
    ctx: &Context,
    issues: &mut hr_domain::Issues,
    field: &'static str,
    type_code: &str,
    code: Option<&str>,
) {
    if let Some(code) = code.filter(|code| !code.is_empty())
        && ctx
            .names
            .items(type_code)
            .iter()
            .all(|item| item.code != code)
    {
        issues.error(
            field,
            format!(
                "「{code}」不在{}里，请重新选择",
                ctx.names.type_name(type_code)
            ),
        );
    }
}

/// 把变动前后的几项写成一句话：`部门：财务部 → 审计部；状态：在岗 → 待岗`。
pub fn describe_change(before: &ChangeFields, after: &ChangeFields) -> String {
    let labels = [
        ("department", "部门"),
        ("position", "职务"),
        ("job_grade", "职级"),
        ("category", "类别"),
        ("employment_status", "状态"),
        ("company_entry_date", "进入本公司时间"),
    ];
    let mut parts = Vec::new();
    for (key, label) in labels {
        let (old, new) = (
            field_of(before, key).unwrap_or("无"),
            field_of(after, key).unwrap_or("无"),
        );
        if old != new {
            parts.push(format!("{label}：{old} → {new}"));
        }
    }
    parts.join("；")
}

fn field_of<'a>(fields: &'a ChangeFields, key: &str) -> Option<&'a str> {
    match key {
        "department" => fields.department.as_deref(),
        "position" => fields.position.as_deref(),
        "job_grade" => fields.job_grade.as_deref(),
        "category" => fields.category.as_deref(),
        "employment_status" => fields.employment_status.as_deref(),
        "company_entry_date" => fields.company_entry_date.as_deref(),
        _ => None,
    }
}

/// 员工列表的筛选条件。`None` / 空串表示不限。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct EmployeeFilter {
    pub department: Option<String>,
    pub status: Option<String>,
    pub category: Option<String>,
    /// 姓名、工号或身份证号的关键字，按"包含"匹配，不区分大小写。
    pub keyword: String,
    /// 把已经作废的档案也列出来（撤销作废要从这里找到它）。默认不列。
    pub include_voided: bool,
}

impl EmployeeFilter {
    /// 是否没有任何条件（"显示已作废"是放宽范围，不算条件）。
    pub fn is_empty(&self) -> bool {
        self.department.is_none()
            && self.status.is_none()
            && self.category.is_none()
            && self.keyword.trim().is_empty()
    }

    /// 这一行是否满足部门、状态、类别三项。关键字不在这一步筛：行数据里只有掩码的身份证号，
    /// 关键字（含身份证号）在取数时按 [`keyword_hits`] 匹配过了。
    pub fn matches(&self, row: &crate::model::EmployeeRow) -> bool {
        self.department
            .as_deref()
            .is_none_or(|value| value == row.department)
            && self
                .status
                .as_deref()
                .is_none_or(|value| value == row.status)
            && self
                .category
                .as_deref()
                .is_none_or(|value| value == row.category)
    }
}

/// 关键字是否命中这个人的姓名、工号或身份证号（按"包含"匹配，不区分大小写）。空关键字都算命中。
pub(crate) fn keyword_hits(keyword: &str, name: &str, employee_no: &str, id_number: &str) -> bool {
    let keyword = keyword.trim().to_lowercase();
    keyword.is_empty()
        || name.to_lowercase().contains(&keyword)
        || employee_no.to_lowercase().contains(&keyword)
        || id_number.to_lowercase().contains(&keyword)
}

/// 员工的从表在一次详情查询里一次取齐。
pub(crate) struct Records {
    pub contracts: Vec<Contract>,
    pub education: Vec<Education>,
    pub qualifications: Vec<Qualification>,
    /// 全部变动履历（含已撤销的），按生效日期排列。
    pub changes: Vec<EmploymentChange>,
    pub assessments: Vec<hr_domain::model::Assessment>,
    /// 现行一段的离职记录（日期最新的一条）。
    pub departure: Option<hr_domain::model::Departure>,
    /// 复职前各段的离职记录，日期新的在前。
    pub past_departures: Vec<hr_domain::model::Departure>,
    /// 现行一段的内退记录。
    pub early_retirement: Option<EarlyRetirement>,
}

impl Records {
    /// `departed`：这个人现在是离职、退休状态。是的话日期最新的一条离职记录是"现行一段"的；
    /// 复职回在岗的人没有现行的离职记录，历次离职都算历史。
    pub(crate) fn load(
        conn: &rusqlite::Connection,
        id: hr_domain::model::EmployeeId,
        departed: bool,
    ) -> Result<Self, AppError> {
        let mut live = repo::records::live_departures(conn, id)?;
        let departure = departed.then(|| live.pop()).flatten();
        live.reverse();
        Ok(Self {
            contracts: repo::records::contracts(conn, id, false)?,
            education: repo::records::educations(conn, id, false)?,
            qualifications: repo::records::qualifications(conn, id, false)?,
            changes: repo::records::changes(conn, id)?,
            assessments: repo::records::assessments(conn, id, false)?,
            departure,
            past_departures: live,
            early_retirement: repo::records::early_retirement(conn, id, false)?,
        })
    }
}
