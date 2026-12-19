//! 组织与岗位、数据字典的维护。
//!
//! 这些都是使用者维护的"档案"：新增、改名、调整顺序、停用。停用的档案不再出现在下拉里，
//! 已经在用它的业务数据照常显示原来的名称。这里不做物理删除。

use hr_domain::model::codes;
use hr_domain::model::{
    Department, DictItem, DictType, DictionaryGroup, ItemStatus, JobGrade, Position, Unit,
};
use hr_storage::repo;

use crate::error::AppError;
use crate::service::HrService;

const ENTITY_UNIT: &str = "unit";
const ENTITY_DEPARTMENT: &str = "department";
const ENTITY_POSITION: &str = "position";
const ENTITY_JOB_GRADE: &str = "job_grade";
const ENTITY_DICT_ITEM: &str = "dict_item";

fn not_blank(text: &str, what: &str) -> Result<(), AppError> {
    if text.trim().is_empty() {
        return Err(AppError::message(format!("{what}不能是空白")));
    }
    Ok(())
}

/// 新增的档案编码为空时，按名称生成一个：只留字母、数字、下划线；一个都不剩就用序号。
pub(crate) fn suggest_code(name: &str, taken: &[String], fallback: &str) -> String {
    let base: String = name
        .chars()
        .map(|ch| {
            if ch.is_ascii_alphanumeric() {
                ch.to_ascii_lowercase()
            } else if ch.is_whitespace() {
                '_'
            } else {
                '\u{0}'
            }
        })
        .filter(|ch| *ch != '\u{0}')
        .collect();
    let base = if base.is_empty() {
        fallback.to_string()
    } else {
        base
    };
    let mut candidate = base.clone();
    let mut serial = 2;
    while taken.contains(&candidate) {
        candidate = format!("{base}_{serial}");
        serial += 1;
    }
    candidate
}

/// 流水编码：`D01`、`D02`……跳过已经占用的。
pub(crate) fn serial_code(prefix: &str, taken: &[String]) -> String {
    let mut serial = 1u32;
    loop {
        let code = format!("{prefix}{serial:02}");
        if !taken.contains(&code) {
            return code;
        }
        serial += 1;
    }
}

/// 导入时给自动新增的档案起编码：名称里有字母数字的就用它（职级 `R12`），
/// 纯中文的名称用流水编码（部门 `D01`、职务 `P01`、取值 `v01`）。
pub(crate) fn new_code(name: &str, prefix: &str, taken: &[String]) -> String {
    let code = suggest_code(name, taken, "");
    if code.is_empty() {
        serial_code(prefix, taken)
    } else {
        code
    }
}

impl HrService {
    /// 全部单位，按排序值。
    pub fn units(&self) -> Result<Vec<Unit>, AppError> {
        self.read(|storage| Ok(repo::org::units(storage)?))
    }

    /// 新增（编号是 0）或修改一个单位。返回是不是新增。
    pub fn save_unit(&self, unit: &mut Unit) -> Result<bool, AppError> {
        not_blank(&unit.name, "单位名称")?;
        let creating = unit.id.0 == 0;
        if creating && unit.code.trim().is_empty() {
            // 编码留空时自动起一个（U01、U02……）
            let taken: Vec<String> = self
                .units()?
                .iter()
                .map(|found| found.code.clone())
                .collect();
            unit.code = serial_code("U", &taken);
        }
        let snapshot = unit.clone();
        self.transaction(|tx| {
            let result = if creating {
                repo::org::insert_unit(tx, unit, &hr_domain::clock::now_text(), &self.operator)
            } else {
                repo::org::update_unit(tx, unit, &hr_domain::clock::now_text(), &self.operator)
            };
            match result {
                Ok(()) => {}
                Err(err) if err.is_unique_violation() => {
                    return Err(AppError::message(format!(
                        "编码「{}」已经被别的单位用了",
                        snapshot.code
                    )));
                }
                Err(err) => return Err(err.into()),
            }
            self.audit(
                tx,
                action_code(creating),
                ENTITY_UNIT,
                &unit.id.0.to_string(),
                format!(
                    "{}单位「{}」",
                    if creating { "新增" } else { "修改" },
                    snapshot.name
                ),
                "",
            )
        })?;
        Ok(creating)
    }

    /// 全部部门，按单位、排序值排列。
    pub fn departments(&self) -> Result<Vec<Department>, AppError> {
        self.read(|storage| Ok(repo::org::departments(storage, None)?))
    }

    /// 新增或修改一个部门。上级部门不存在时数据库会拒绝，提示里说明原因。
    pub fn save_department(&self, department: &mut Department) -> Result<bool, AppError> {
        not_blank(&department.name, "部门名称")?;
        let creating = department.id.0 == 0;
        if creating && department.code.trim().is_empty() {
            // 编码留空时自动起一个（D01、D02……）；同一单位里编码不能重复
            let taken: Vec<String> = self
                .departments()?
                .iter()
                .filter(|found| found.unit_id == department.unit_id)
                .map(|found| found.code.clone())
                .collect();
            department.code = serial_code("D", &taken);
        }
        let snapshot = department.clone();
        self.transaction(|tx| {
            let result = if creating {
                repo::org::insert_department(
                    tx,
                    department,
                    &hr_domain::clock::now_text(),
                    &self.operator,
                )
            } else {
                repo::org::update_department(
                    tx,
                    department,
                    &hr_domain::clock::now_text(),
                    &self.operator,
                )
            };
            match result {
                Ok(()) => {}
                Err(err) if err.is_foreign_key_violation() => {
                    return Err(AppError::message("上级部门不存在，请重新选择"));
                }
                Err(err) if err.is_unique_violation() => {
                    return Err(AppError::message(format!(
                        "编码「{}」已经被同一单位里的别的部门用了",
                        snapshot.code
                    )));
                }
                Err(err) => return Err(err.into()),
            }
            self.audit(
                tx,
                action_code(creating),
                ENTITY_DEPARTMENT,
                &department.id.0.to_string(),
                format!(
                    "{}部门「{}」",
                    if creating { "新增" } else { "修改" },
                    snapshot.name
                ),
                "",
            )
        })?;
        Ok(creating)
    }

    /// 全部职务，按排序值。
    pub fn positions(&self) -> Result<Vec<Position>, AppError> {
        self.read(|storage| Ok(repo::org::positions(storage)?))
    }

    /// 新增或修改一个职务。
    pub fn save_position(&self, position: &mut Position) -> Result<bool, AppError> {
        not_blank(&position.name, "职务名称")?;
        let creating = position.id.0 == 0;
        if position.code.trim().is_empty() {
            position.code = suggest_code(&position.name, &taken_codes(&self.positions()?), "post");
        }
        let snapshot = position.clone();
        self.transaction(|tx| {
            let result = if creating {
                repo::org::insert_position(
                    tx,
                    position,
                    &hr_domain::clock::now_text(),
                    &self.operator,
                )
            } else {
                repo::org::update_position(
                    tx,
                    position,
                    &hr_domain::clock::now_text(),
                    &self.operator,
                )
            };
            match result {
                Ok(()) => {}
                Err(err) if err.is_unique_violation() => {
                    return Err(AppError::message(format!(
                        "职务「{}」已经存在",
                        snapshot.name
                    )));
                }
                Err(err) => return Err(err.into()),
            }
            self.audit(
                tx,
                action_code(creating),
                ENTITY_POSITION,
                &position.id.0.to_string(),
                format!(
                    "{}职务「{}」",
                    if creating { "新增" } else { "修改" },
                    snapshot.name
                ),
                "",
            )
        })?;
        Ok(creating)
    }

    /// 全部职级，按排序值。
    pub fn job_grades(&self) -> Result<Vec<JobGrade>, AppError> {
        self.read(|storage| Ok(repo::org::job_grades(storage)?))
    }

    /// 新增或修改一个职级。
    pub fn save_job_grade(&self, grade: &mut JobGrade) -> Result<bool, AppError> {
        not_blank(&grade.code, "职级编码")?;
        not_blank(&grade.name, "职级名称")?;
        let creating = grade.id.0 == 0;
        let snapshot = grade.clone();
        self.transaction(|tx| {
            let result = if creating {
                repo::org::insert_job_grade(
                    tx,
                    grade,
                    &hr_domain::clock::now_text(),
                    &self.operator,
                )
            } else {
                repo::org::update_job_grade(
                    tx,
                    grade,
                    &hr_domain::clock::now_text(),
                    &self.operator,
                )
            };
            match result {
                Ok(()) => {}
                Err(err) if err.is_unique_violation() => {
                    return Err(AppError::message(format!(
                        "职级「{}」已经存在",
                        snapshot.code
                    )));
                }
                Err(err) => return Err(err.into()),
            }
            self.audit(
                tx,
                action_code(creating),
                ENTITY_JOB_GRADE,
                &grade.id.0.to_string(),
                format!(
                    "{}职级「{}」",
                    if creating { "新增" } else { "修改" },
                    snapshot.name
                ),
                "",
            )
        })?;
        Ok(creating)
    }

    // --- 数据字典 -----------------------------------------------------------

    /// 全部字典类型，按录入的先后（也就是预置的顺序）。
    pub fn dictionary_types(&self) -> Result<Vec<DictType>, AppError> {
        self.read(|storage| Ok(repo::dict::dict_types(storage)?))
    }

    /// 一种字典的全部取值，按排序值。
    pub fn dictionary_items(&self, type_code: &str) -> Result<Vec<DictItem>, AppError> {
        self.read(|storage| Ok(repo::dict::dict_items(storage, type_code)?))
    }

    /// 某种字典里启用的取值：编码和名称，给下拉框用。
    pub fn dict_options(&self, type_code: &str) -> Result<Vec<(String, String)>, AppError> {
        Ok(self
            .dictionary_items(type_code)?
            .into_iter()
            .filter(|item| item.enabled)
            .map(|item| (item.code, item.name))
            .collect())
    }

    /// 新增（编码为空时自动起一个）或修改一个取值。
    ///
    /// 系统内置字典的取值只读；程序依赖的取值不能停用；编码一经使用不再修改。
    pub fn save_dict_item(&self, item: &mut DictItem) -> Result<bool, AppError> {
        not_blank(&item.name, "取值名称")?;
        if item.type_code.trim().is_empty() {
            return Err(AppError::message("没有指定是哪一种字典"));
        }
        let existing = self.dictionary_items(&item.type_code)?;
        let Some(kind) = self
            .dictionary_types()?
            .into_iter()
            .find(|kind| kind.code == item.type_code)
        else {
            return Err(AppError::message(format!(
                "没有名为「{}」的字典",
                item.type_code
            )));
        };
        if kind.group.read_only() {
            return Err(AppError::message(format!(
                "「{}」是系统内置的字典，取值不能修改",
                kind.name
            )));
        }
        let creating = existing
            .iter()
            .all(|found: &DictItem| found.code != item.code);
        if creating {
            let taken: Vec<String> = existing.iter().map(|found| found.code.clone()).collect();
            if item.code.trim().is_empty() {
                item.code = suggest_code(&item.name, &taken, "item");
            }
            item.sort_order = existing.len() as u32;
        } else {
            let stored = existing
                .iter()
                .find(|found| found.code == item.code)
                .expect("刚才确认过存在");
            // 编码、所属字典、是否程序依赖的取值都不改，沿用库里的
            item.type_code = stored.type_code.clone();
            item.builtin = stored.builtin;
            item.reference_count = stored.reference_count;
        }
        if item.builtin && !item.enabled {
            return Err(AppError::message(format!(
                "「{}」是程序要用到的取值，不能停用",
                item.name
            )));
        }
        let snapshot = item.clone();
        self.transaction(|tx| {
            let result = if creating {
                repo::dict::insert_dict_item(
                    tx,
                    item,
                    &hr_domain::clock::now_text(),
                    &self.operator,
                )
            } else {
                repo::dict::update_dict_item(
                    tx,
                    item,
                    &hr_domain::clock::now_text(),
                    &self.operator,
                )
            };
            match result {
                Ok(()) => {}
                Err(err) if err.is_unique_violation() => {
                    return Err(AppError::message(format!(
                        "编码「{}」已经被这个字典里的别的取值用了",
                        snapshot.code
                    )));
                }
                Err(err) => return Err(err.into()),
            }
            self.audit(
                tx,
                codes::audit::DICT_MAINTAIN,
                ENTITY_DICT_ITEM,
                &format!("{}:{}", snapshot.type_code, snapshot.code),
                format!(
                    "{}字典「{}」的取值「{}」{}",
                    if creating { "新增" } else { "修改" },
                    kind.name,
                    snapshot.name,
                    if snapshot.enabled { "" } else { "（停用）" }
                ),
                "",
            )
        })?;
        Ok(creating)
    }

    /// 给某种字典加一个取值：只给名称，编码自动起。导入时遇到字典里没有的取值又选了"新增"时用。
    pub fn add_dict_item(&self, type_code: &str, name: &str) -> Result<DictItem, AppError> {
        let mut item = DictItem {
            type_code: type_code.to_string(),
            code: String::new(),
            name: name.trim().to_string(),
            sort_order: 0,
            description: String::new(),
            enabled: true,
            attrs: hr_domain::model::ItemAttrs::default(),
            builtin: false,
            reference_count: 0,
        };
        self.save_dict_item(&mut item)?;
        Ok(item)
    }

    /// 把 `from_code` 这个取值合并到同一字典的 `to_code`：业务数据里用到它的地方全部改写，
    /// 它自己停用。返回改写了几条业务数据。
    pub fn merge_dict_item(
        &self,
        type_code: &str,
        from_code: &str,
        to_code: &str,
    ) -> Result<usize, AppError> {
        let items = self.dictionary_items(type_code)?;
        let name = |code: &str| -> String {
            items
                .iter()
                .find(|item| item.code == code)
                .map_or_else(|| code.to_string(), |item| item.name.clone())
        };
        let (from_name, to_name) = (name(from_code).to_string(), name(to_code).to_string());
        let kind_name = self
            .read(|conn| Ok(repo::dict::dict_types(conn)?))?
            .into_iter()
            .find(|kind| kind.code == type_code)
            .map_or_else(|| type_code.to_string(), |kind| kind.name);
        // 合并会改写很多记录，先自动备份；备份没做成就不合并
        let (_, rewritten) = self.guarded_transaction(
            hr_storage::backup::PREFIX_BEFORE_MERGE,
            |tx, _ctx, safety| {
                let report = repo::dict::merge_dict_item_in(
                    tx,
                    type_code,
                    from_code,
                    to_code,
                    &hr_domain::clock::now_text(),
                    &self.operator,
                )?;
                self.audit(
                    tx,
                    codes::audit::DICT_MAINTAIN,
                    ENTITY_DICT_ITEM,
                    &format!("{type_code}:{from_code}"),
                    format!(
                        "把字典「{kind_name}」的取值「{from_name}」合并到「{to_name}」，改写了 {} 条数据；合并前的数据备份在 {}",
                        report.rewritten,
                        safety.display()
                    ),
                    "",
                )?;
                Ok(report.rewritten)
            },
        )?;
        Ok(rewritten)
    }

    /// 一个取值被多少条业务数据引用（停用、合并之前给使用者看的数）。
    pub fn dict_reference_count(&self, type_code: &str, code: &str) -> Result<u32, AppError> {
        self.read(|conn| {
            Ok(repo::dict::dict_items(conn, type_code)?
                .into_iter()
                .find(|item| item.code == code)
                .map_or(0, |item| item.reference_count))
        })
    }
}

fn action_code(creating: bool) -> &'static str {
    if creating {
        codes::audit::REGISTER
    } else {
        codes::audit::MODIFY
    }
}

fn taken_codes(items: &[Position]) -> Vec<String> {
    items.iter().map(|item| item.code.clone()).collect()
}

/// 组织档案的启用状态在界面上的说法。
pub fn status_label(status: ItemStatus) -> &'static str {
    status.label()
}

/// 字典分组在界面上的说法。
pub fn group_label(group: DictionaryGroup) -> &'static str {
    group.label()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn new_codes_use_the_name_when_it_has_letters_or_digits() {
        let taken = [
            "r7".to_string(),
            "D01".to_string(),
            "v01".to_string(),
            "v02".to_string(),
        ];
        assert_eq!(new_code("R12（管理）", "R", &taken), "r12");
        assert_eq!(
            new_code("投资部", "D", &taken),
            "D02",
            "中文名用流水编码，跳过已占用的"
        );
        assert_eq!(new_code("无党派人士", "v", &taken), "v03");
        assert_eq!(serial_code("P", &[]), "P01");
        assert_eq!(suggest_code("R7", &["r7".to_string()], "post"), "r7_2");
    }
}
