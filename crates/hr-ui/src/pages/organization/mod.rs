//! 组织与岗位页：左侧是单位和部门，右侧两个页签是职务和职级（设计方案 5.3 节）。
//!
//! 这些都是基础档案：新增、改名、调整顺序、停用。停用后不再出现在下拉里，已经在用它的
//! 数据照常显示原名称。这里不做物理删除。

mod form;

pub use form::OrgKind;

use std::sync::Arc;

use gpui_kit::component::StyledExt;
use gpui_kit::component::button::ButtonVariants as _;
use gpui_kit::component::tab::{Tab, TabBar};
use gpui_kit::component::table::{TableEvent, TableState};
use gpui_kit::component::{ActiveTheme, Disableable, WindowExt};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, AppContext, Context, ElementId, Entity, InteractiveElement, IntoElement,
    ParentElement, Render, Styled, TestSupportExt, Window, div, px,
};

use hr_app::{
    Department, DepartmentId, HrService, ItemStatus, JobGrade, JobGradeId, Position, PositionId,
    Unit, UnitId,
};
use hr_domain::model::codes;

use crate::grid::{self, GridCell, GridColumn, GridTable, TagKind};
use crate::metrics::{inline_button, standard_button};
use crate::support::{self, DataHub, form_dialog};
use crate::table_fit;
use crate::widgets;

use form::{OrgForm, OrgFormInput};

/// 左侧卡片的宽度。
const SIDE_WIDTH: gpui_kit::Pixels = px(470.);
/// 单位表的高度：单位一般只有一两个，多出来时自己滚动。
const UNIT_LIST_HEIGHT: gpui_kit::Pixels = px(132.);

const UNIT_COLUMNS: [GridColumn; 4] = [
    GridColumn::new("name", "单位名称", 190.),
    GridColumn::new("short_name", "简称", 100.),
    GridColumn::right("sort", "排序", 60.),
    GridColumn::new("status", "状态", 84.),
];
// 基准宽度加起来（448）不超过左侧卡片的宽度（468）：这张表在 1366 宽的窗口下不该出现横向滚动
const DEPARTMENT_COLUMNS: [GridColumn; 5] = [
    GridColumn::new("name", "部门", 124.),
    GridColumn::new("unit", "所属单位", 100.),
    GridColumn::new("parent", "上级部门", 92.),
    GridColumn::right("sort", "排序", 60.),
    GridColumn::new("status", "状态", 72.),
];
const POSITION_COLUMNS: [GridColumn; 4] = [
    GridColumn::new("name", "职务", 200.),
    GridColumn::new("code", "编码", 150.),
    GridColumn::right("sort", "排序", 70.),
    GridColumn::new("status", "状态", 90.),
];
const GRADE_COLUMNS: [GridColumn; 5] = [
    GridColumn::new("code", "职级", 90.),
    GridColumn::new("name", "名称", 160.),
    GridColumn::new("track", "通道", 120.),
    GridColumn::right("sort", "排序", 70.),
    GridColumn::new("status", "状态", 90.),
];

/// 页面上的三张表。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Which {
    Unit,
    Department,
    PositionOrGrade,
}

/// 表里选中的那一行。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Selection {
    Unit(UnitId),
    Department(DepartmentId),
    Position(PositionId),
    Grade(JobGradeId),
}

/// 右侧的页签。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum OrgTab {
    Positions,
    Grades,
}

/// 启用 / 停用标签。
fn status_cell(active: bool) -> GridCell {
    if active {
        GridCell::Tag(TagKind::Success, "启用".to_string())
    } else {
        GridCell::Tag(TagKind::Neutral, "停用".to_string())
    }
}

fn is_active(status: ItemStatus) -> bool {
    status == ItemStatus::Active
}

fn unit_name(units: &[Unit], id: Option<UnitId>) -> String {
    id.and_then(|id| units.iter().find(|unit| unit.id == id))
        .map_or_else(String::new, |unit| unit.name.clone())
}

fn department_name(departments: &[Department], id: Option<DepartmentId>) -> String {
    id.and_then(|id| departments.iter().find(|department| department.id == id))
        .map_or_else(String::new, |department| department.name.clone())
}

fn track_name(tracks: &[(String, String)], code: &Option<String>) -> String {
    code.as_ref()
        .and_then(|code| tracks.iter().find(|(track, _)| track == code))
        .map_or_else(String::new, |(_, name)| name.clone())
}

/// 组织与岗位页。
pub struct OrganizationPage {
    service: Arc<HrService>,
    hub: Entity<DataHub>,
    units: Vec<Unit>,
    departments: Vec<Department>,
    /// 部门在表里的顺序：按单位，一级部门在前，下面是它的子部门。
    ordered: Vec<Department>,
    positions: Vec<Position>,
    grades: Vec<JobGrade>,
    /// 职级通道：编码和名称。
    tracks: Vec<(String, String)>,
    selection: Option<Selection>,
    tab: OrgTab,
    load_error: Option<String>,
    unit_table: Entity<TableState<GridTable>>,
    department_table: Entity<TableState<GridTable>>,
    archive_table: Entity<TableState<GridTable>>,
    form: Option<Entity<OrgForm>>,
}

impl OrganizationPage {
    pub fn new(
        service: Arc<HrService>,
        hub: &Entity<DataHub>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let unit_table = grid::new_table(UNIT_COLUMNS.to_vec(), true, window, cx);
        let department_table = grid::new_table(DEPARTMENT_COLUMNS.to_vec(), true, window, cx);
        let archive_table = grid::new_table(POSITION_COLUMNS.to_vec(), true, window, cx);
        for (table, which) in [
            (&unit_table, Which::Unit),
            (&department_table, Which::Department),
            (&archive_table, Which::PositionOrGrade),
        ] {
            cx.subscribe_in(table, window, move |this, _, event: &TableEvent, _, cx| {
                this.on_table_event(which, event, cx);
            })
            .detach();
        }
        // 别的页面改了档案（导入时自动新增部门、职务……），这里跟着更新
        cx.observe(hub, |this, _, cx| this.reload(cx)).detach();

        let mut page = Self {
            service,
            hub: hub.clone(),
            units: Vec::new(),
            departments: Vec::new(),
            ordered: Vec::new(),
            positions: Vec::new(),
            grades: Vec::new(),
            tracks: Vec::new(),
            selection: None,
            tab: OrgTab::Positions,
            load_error: None,
            unit_table,
            department_table,
            archive_table,
            form: None,
        };
        page.reload(cx);
        page
    }

    /// 当前选中的是哪一种档案；没选中时是 `None`。
    fn selected_kind(&self) -> Option<OrgKind> {
        self.selection.map(|selection| match selection {
            Selection::Unit(_) => OrgKind::Unit,
            Selection::Department(_) => OrgKind::Department,
            Selection::Position(_) => OrgKind::Position,
            Selection::Grade(_) => OrgKind::Grade,
        })
    }

    /// 右侧页签对应的那种档案。
    fn tab_kind(&self) -> OrgKind {
        match self.tab {
            OrgTab::Positions => OrgKind::Position,
            OrgTab::Grades => OrgKind::Grade,
        }
    }

    /// 重新取数。
    fn reload(&mut self, cx: &mut Context<Self>) {
        let loaded = self.service.units().and_then(|units| {
            Ok((
                units,
                self.service.departments()?,
                self.service.positions()?,
                self.service.job_grades()?,
                self.service.dict_options(codes::dict::JOB_TRACK)?,
            ))
        });
        match loaded {
            Ok((units, departments, positions, grades, tracks)) => {
                self.load_error = None;
                self.units = units;
                self.departments = departments;
                self.positions = positions;
                self.grades = grades;
                self.tracks = tracks;
                self.ordered = self.order_departments();
                // 选中的那一行在新的数据里可能已经没有了
                self.selection = None;
                self.refresh_tables(cx);
            }
            Err(error) => self.load_error = Some(error.to_string()),
        }
        cx.notify();
    }

    /// 部门在表里的顺序：按单位的顺序，每个单位里一级部门在前（按排序值），下面依次是它的子部门。
    fn order_departments(&self) -> Vec<Department> {
        let children_of = |parent: Option<DepartmentId>, unit: UnitId| -> Vec<Department> {
            let mut found: Vec<Department> = self
                .departments
                .iter()
                .filter(|department| department.unit_id == unit && department.parent_id == parent)
                .cloned()
                .collect();
            found.sort_by(|a, b| {
                a.sort_order
                    .cmp(&b.sort_order)
                    .then_with(|| a.code.cmp(&b.code))
            });
            found
        };
        let mut ordered = Vec::new();
        for unit in &self.units {
            let mut level = children_of(None, unit.id);
            let mut at = 0;
            while at < level.len() {
                let children = children_of(Some(level[at].id), unit.id);
                level.extend(children);
                at += 1;
            }
            ordered.extend(level);
        }
        ordered
    }

    /// 把档案摆进三张表。
    fn refresh_tables(&mut self, cx: &mut Context<Self>) {
        grid::show_rows(
            &self.unit_table,
            self.units
                .iter()
                .map(|unit| {
                    vec![
                        GridCell::text(unit.name.clone()),
                        GridCell::text(unit.short_name.clone()),
                        GridCell::number(unit.sort_order),
                        status_cell(is_active(unit.status)),
                    ]
                })
                .collect(),
            cx,
        );
        grid::show_rows(
            &self.department_table,
            self.ordered
                .iter()
                .map(|department| {
                    vec![
                        GridCell::text(department.name.clone()),
                        GridCell::text(unit_name(&self.units, Some(department.unit_id))),
                        GridCell::text(department_name(&self.departments, department.parent_id)),
                        GridCell::number(department.sort_order),
                        status_cell(is_active(department.status)),
                    ]
                })
                .collect(),
            cx,
        );
        // 右边的表在职务和职级之间共用，行按当前页签的那一种来
        let rows = match self.tab {
            OrgTab::Positions => self
                .positions
                .iter()
                .map(|position| {
                    vec![
                        GridCell::text(position.name.clone()),
                        GridCell::text(position.code.clone()),
                        GridCell::number(position.sort_order),
                        status_cell(is_active(position.status)),
                    ]
                })
                .collect(),
            OrgTab::Grades => self
                .grades
                .iter()
                .map(|grade| {
                    vec![
                        GridCell::text(grade.code.clone()),
                        GridCell::text(grade.name.clone()),
                        GridCell::text(track_name(&self.tracks, &grade.track)),
                        GridCell::number(grade.sort_order),
                        status_cell(is_active(grade.status)),
                    ]
                })
                .collect(),
        };
        grid::show_rows(&self.archive_table, rows, cx);
    }

    /// 换掉右边那张表的列（切换职务 / 职级页签时用）。使用者拖出来的列宽会随之回到默认。
    fn rebuild_archive_table(&mut self, cx: &mut Context<Self>) {
        let columns = match self.tab {
            OrgTab::Positions => POSITION_COLUMNS.to_vec(),
            OrgTab::Grades => GRADE_COLUMNS.to_vec(),
        };
        self.archive_table.update(cx, |table, cx| {
            *table.delegate_mut() = GridTable::new(columns);
            table.refresh(cx);
        });
    }

    fn on_table_event(&mut self, which: Which, event: &TableEvent, cx: &mut Context<Self>) {
        match event {
            TableEvent::SelectRow(row_ix) => {
                let selection = match which {
                    Which::Unit => self.units.get(*row_ix).map(|unit| Selection::Unit(unit.id)),
                    Which::Department => self
                        .ordered
                        .get(*row_ix)
                        .map(|department| Selection::Department(department.id)),
                    Which::PositionOrGrade => match self.tab {
                        OrgTab::Positions => self
                            .positions
                            .get(*row_ix)
                            .map(|position| Selection::Position(position.id)),
                        OrgTab::Grades => self
                            .grades
                            .get(*row_ix)
                            .map(|grade| Selection::Grade(grade.id)),
                    },
                };
                if selection != self.selection {
                    self.selection = selection;
                    // 另外的表里不再保留高亮，免得看着像同时选中了两条
                    for other in [Which::Unit, Which::Department, Which::PositionOrGrade] {
                        if other != which {
                            self.table(other)
                                .update(cx, |table, cx| table.clear_selection(cx));
                        }
                    }
                    cx.notify();
                }
            }
            // 使用者拖完了列边界：记住新的宽度，之后窗口变宽变窄都按它来分配
            TableEvent::ColumnWidthsChanged(widths) => {
                table_fit::after_column_resize(self.table(which), widths, cx);
            }
            _ => {}
        }
    }

    fn table(&self, which: Which) -> &Entity<TableState<GridTable>> {
        match which {
            Which::Unit => &self.unit_table,
            Which::Department => &self.department_table,
            Which::PositionOrGrade => &self.archive_table,
        }
    }

    /// 切换右边的页签（点页签、界面测试用）。
    pub fn set_tab(&mut self, positions: bool, cx: &mut Context<Self>) {
        self.tab = if positions {
            OrgTab::Positions
        } else {
            OrgTab::Grades
        };
        self.selection = None;
        self.archive_table
            .update(cx, |table, cx| table.clear_selection(cx));
        self.rebuild_archive_table(cx);
        self.refresh_tables(cx);
        cx.notify();
    }

    /// 此刻打开着的表单里某个字段的问题说明（界面测试用）；没有打开表单时是 `None`。
    pub fn form_problem(&self, field: &'static str, cx: &App) -> Option<String> {
        let form = self.form.as_ref()?;
        form.read(cx)
            .errors
            .iter()
            .find(|(name, _)| *name == field)
            .map(|(_, message)| message.clone())
    }

    /// 当前显示的档案名称：左边是单位和部门，右边是当前页签的那一种（界面测试用）。
    pub fn names(&self, kind: OrgKind) -> Vec<String> {
        match kind {
            OrgKind::Unit => self.units.iter().map(|unit| unit.name.clone()).collect(),
            OrgKind::Department => self
                .ordered
                .iter()
                .map(|department| department.name.clone())
                .collect(),
            OrgKind::Position => self
                .positions
                .iter()
                .map(|position| position.name.clone())
                .collect(),
            OrgKind::Grade => self.grades.iter().map(|grade| grade.name.clone()).collect(),
        }
    }

    /// 某一条档案此刻是启用还是停用；没有这一条时是 `None`（界面测试用）。
    pub fn is_active(&self, kind: OrgKind, name: &str) -> Option<bool> {
        match kind {
            OrgKind::Unit => self
                .units
                .iter()
                .find(|unit| unit.name == name)
                .map(|unit| is_active(unit.status)),
            OrgKind::Department => self
                .ordered
                .iter()
                .find(|department| department.name == name)
                .map(|department| is_active(department.status)),
            OrgKind::Position => self
                .positions
                .iter()
                .find(|position| position.name == name)
                .map(|position| is_active(position.status)),
            OrgKind::Grade => self
                .grades
                .iter()
                .find(|grade| grade.name == name)
                .map(|grade| is_active(grade.status)),
        }
    }

    /// 选中某一种档案（界面测试用：直接按名称选中，不用去点表格的某一行）。
    pub fn select_named(&mut self, kind: OrgKind, name: &str, cx: &mut Context<Self>) {
        let found = |names: &[String]| names.iter().position(|candidate| candidate == name);
        let selection = match kind {
            OrgKind::Unit => {
                found(&self.names(OrgKind::Unit)).map(|ix| Selection::Unit(self.units[ix].id))
            }
            OrgKind::Department => found(&self.names(OrgKind::Department))
                .map(|ix| Selection::Department(self.ordered[ix].id)),
            OrgKind::Position => found(&self.names(OrgKind::Position))
                .map(|ix| Selection::Position(self.positions[ix].id)),
            OrgKind::Grade => {
                found(&self.names(OrgKind::Grade)).map(|ix| Selection::Grade(self.grades[ix].id))
            }
        };
        self.selection = selection;
        cx.notify();
    }

    // --- 新增、修改、停用 -------------------------------------------------------

    /// 打开"新增"的对话框；`kind` 是要新增哪一种档案。
    pub fn open_add(&mut self, kind: OrgKind, window: &mut Window, cx: &mut Context<Self>) {
        self.open_form(kind, None, window, cx);
    }

    /// 打开"修改"的对话框，改当前选中的那一条。
    pub fn open_edit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(selection) = self.selection else {
            support::warn("请先在表里单击要修改的那一行", window, cx);
            return;
        };
        self.open_form(
            self.selected_kind().expect("选中了就一定有种类"),
            Some(selection),
            window,
            cx,
        );
    }

    fn open_form(
        &mut self,
        kind: OrgKind,
        selection: Option<Selection>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (unit, department, position, grade) = match selection {
            Some(Selection::Unit(id)) => (
                self.units.iter().find(|unit| unit.id == id),
                None,
                None,
                None,
            ),
            Some(Selection::Department(id)) => (
                None,
                self.ordered.iter().find(|department| department.id == id),
                None,
                None,
            ),
            Some(Selection::Position(id)) => (
                None,
                None,
                self.positions.iter().find(|position| position.id == id),
                None,
            ),
            Some(Selection::Grade(id)) => (
                None,
                None,
                None,
                self.grades.iter().find(|grade| grade.id == id),
            ),
            None => (None, None, None, None),
        };
        let input = OrgFormInput {
            kind,
            unit,
            department,
            position,
            grade,
            units: &self.units,
            departments: &self.ordered,
            tracks: &self.tracks,
        };
        let creating = selection.is_none();
        let form = cx.new(|cx| OrgForm::new(input, window, cx));
        let page = cx.entity();
        let form_to_save = form.clone();
        form_dialog(
            if creating {
                format!("新增{}", kind.label())
            } else {
                format!("修改{}", kind.label())
            },
            px(560.),
            &form,
            ("org-save", "保存", false),
            move |window, cx| {
                page.update(cx, |page, cx| page.save(&form_to_save, window, cx));
            },
            window,
            cx,
        );
        self.form = Some(form);
    }

    /// 保存表单。必填项没填时把问题写回表单就地显示，对话框不关。
    fn save(&mut self, form: &Entity<OrgForm>, window: &mut Window, cx: &mut Context<Self>) {
        let (kind, id, old_sort, values) = {
            let form = form.read(cx);
            (form.kind, form.id, form.old_sort_order, form.values(cx))
        };
        let creating = id == 0;
        let mut errors: Vec<(&'static str, String)> = Vec::new();
        if values.name.is_empty() {
            errors.push(("name", format!("请填写{}", kind.name_label())));
        }
        if creating && kind == OrgKind::Grade && values.code.is_empty() {
            errors.push(("code", "请填写职级编码，例如 R7".to_string()));
        }
        if !values.sort_order_text.is_empty() && values.sort_order.is_none() {
            errors.push(("sort_order", "排序要填整数".to_string()));
        }
        // 编码和已有的档案重复：就地写在编码框下面，并且说清和谁重复。名称可以重复（不同单位可以有同名的部门），不查。
        // 以前要等保存失败了才在表单最下面出现一句"已经存在"，看不出是哪一栏、和谁重复
        let existing: Vec<(i64, String, String)> = match kind {
            OrgKind::Unit => self
                .units
                .iter()
                .map(|unit| (unit.id.0, unit.code.clone(), unit.name.clone()))
                .collect(),
            OrgKind::Department => self
                .ordered
                .iter()
                .map(|department| {
                    (
                        department.id.0,
                        department.code.clone(),
                        department.name.clone(),
                    )
                })
                .collect(),
            OrgKind::Position => self
                .positions
                .iter()
                .map(|position| (position.id.0, position.code.clone(), position.name.clone()))
                .collect(),
            OrgKind::Grade => self
                .grades
                .iter()
                .map(|grade| (grade.id.0, grade.code.clone(), grade.name.clone()))
                .collect(),
        };
        // 修改时不算它自己
        let others: Vec<_> = existing
            .iter()
            .filter(|(other_id, _, _)| *other_id != id)
            .collect();
        let code = values.code.trim();
        if !code.is_empty()
            && let Some((_, _, owner)) = others
                .iter()
                .find(|(_, taken, _)| taken.trim().eq_ignore_ascii_case(code))
        {
            errors.push((
                "code",
                format!("编码「{code}」已经被「{owner}」占用了，换一个"),
            ));
        }

        let problem = (kind == OrgKind::Department && values.unit_id.is_none())
            .then(|| "请选择所属单位".to_string());
        if !errors.is_empty() || problem.is_some() {
            form.update(cx, |form, cx| {
                form.errors = errors;
                form.problem = problem;
                cx.notify();
            });
            return;
        }
        // 排序留空：新增的排到最后，修改的沿用原来的位置
        let max_of = |numbers: Vec<u32>| numbers.into_iter().max().unwrap_or(0);
        let sort_for = |max: u32| {
            values
                .sort_order
                .unwrap_or(if creating { max + 1 } else { old_sort })
        };
        let status = if values.enabled {
            ItemStatus::Active
        } else {
            ItemStatus::Inactive
        };
        let result = match kind {
            OrgKind::Unit => {
                let max = max_of(self.units.iter().map(|unit| unit.sort_order).collect());
                let mut unit = Unit {
                    id: UnitId(id),
                    code: values.code.clone(),
                    name: values.name.clone(),
                    short_name: if values.short_name.is_empty() {
                        values.name.clone()
                    } else {
                        values.short_name.clone()
                    },
                    sort_order: sort_for(max),
                    status,
                };
                self.service.save_unit(&mut unit).map(|_| unit.name.clone())
            }
            OrgKind::Department => {
                let max = max_of(
                    self.departments
                        .iter()
                        .map(|department| department.sort_order)
                        .collect(),
                );
                let mut department = Department {
                    id: DepartmentId(id),
                    unit_id: values.unit_id.unwrap_or(UnitId(0)),
                    parent_id: values.parent_id,
                    code: values.code.clone(),
                    name: values.name.clone(),
                    sort_order: sort_for(max),
                    status,
                };
                self.service
                    .save_department(&mut department)
                    .map(|_| department.name.clone())
            }
            OrgKind::Position => {
                let max = max_of(
                    self.positions
                        .iter()
                        .map(|position| position.sort_order)
                        .collect(),
                );
                let mut position = Position {
                    id: PositionId(id),
                    code: values.code.clone(),
                    name: values.name.clone(),
                    sort_order: sort_for(max),
                    status,
                };
                self.service
                    .save_position(&mut position)
                    .map(|_| position.name.clone())
            }
            OrgKind::Grade => {
                let max = max_of(self.grades.iter().map(|grade| grade.sort_order).collect());
                let mut grade = JobGrade {
                    id: JobGradeId(id),
                    code: values.code.clone(),
                    name: values.name.clone(),
                    track: values.track.clone(),
                    sort_order: sort_for(max),
                    status,
                };
                self.service
                    .save_job_grade(&mut grade)
                    .map(|_| grade.name.clone())
            }
        };
        match result {
            Ok(name) => {
                window.close_dialog(cx);
                self.form = None;
                self.after_change(cx);
                support::success(
                    format!(
                        "{}{}「{name}」",
                        if creating { "已新增" } else { "已修改" },
                        kind.label()
                    ),
                    window,
                    cx,
                );
            }
            Err(error) => form.update(cx, |form, cx| {
                form.problem = Some(error.to_string());
                cx.notify();
            }),
        }
    }

    /// 把选中的那一条停用或重新启用。
    pub fn toggle_status(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(selection) = self.selection else {
            support::warn("请先在表里单击要停用或启用的那一行", window, cx);
            return;
        };
        let flip = |status: ItemStatus| {
            if status == ItemStatus::Active {
                ItemStatus::Inactive
            } else {
                ItemStatus::Active
            }
        };
        let result = match selection {
            Selection::Unit(id) => self.units.iter().find(|unit| unit.id == id).map(|unit| {
                let mut unit = unit.clone();
                unit.status = flip(unit.status);
                (
                    unit.status == ItemStatus::Active,
                    self.service.save_unit(&mut unit),
                )
            }),
            Selection::Department(id) => self
                .ordered
                .iter()
                .find(|department| department.id == id)
                .map(|department| {
                    let mut department = department.clone();
                    department.status = flip(department.status);
                    (
                        department.status == ItemStatus::Active,
                        self.service.save_department(&mut department),
                    )
                }),
            Selection::Position(id) => self
                .positions
                .iter()
                .find(|position| position.id == id)
                .map(|position| {
                    let mut position = position.clone();
                    position.status = flip(position.status);
                    (
                        position.status == ItemStatus::Active,
                        self.service.save_position(&mut position),
                    )
                }),
            Selection::Grade(id) => self
                .grades
                .iter()
                .find(|grade| grade.id == id)
                .map(|grade| {
                    let mut grade = grade.clone();
                    grade.status = flip(grade.status);
                    (
                        grade.status == ItemStatus::Active,
                        self.service.save_job_grade(&mut grade),
                    )
                }),
        };
        match result {
            Some((now_active, Ok(_))) => {
                self.after_change(cx);
                support::success(
                    format!(
                        "已{}这条{}",
                        if now_active { "启用" } else { "停用" },
                        self.selected_kind().map_or("档案", OrgKind::label)
                    ),
                    window,
                    cx,
                );
            }
            Some((_, Err(error))) => support::failure(error.to_string(), window, cx),
            None => support::warn("这一条已经不在了，请重新选择", window, cx),
        }
    }

    /// 改了数据之后：登记变更、自己马上重新取数。
    fn after_change(&mut self, cx: &mut Context<Self>) {
        self.hub.update(cx, |hub, cx| hub.touch(cx));
        self.reload(cx);
    }

    // --- 渲染 ---------------------------------------------------------------
    /// 现在选中的是不是这一种档案，以及选中的那份是否还在用。
    ///
    /// 页面上的"修改 / 停用 / 启用"都是针对选中的那一行：选中的不是这一种档案时按钮要变灰，
    /// 按钮上写"停用"还是"启用"看那份档案现在的状态。
    fn selection_state(&self, kind: OrgKind) -> (bool, bool) {
        let active = match (kind, self.selection) {
            (OrgKind::Unit, Some(Selection::Unit(id))) => self
                .units
                .iter()
                .any(|unit| unit.id == id && is_active(unit.status)),
            (OrgKind::Department, Some(Selection::Department(id))) => self
                .ordered
                .iter()
                .any(|department| department.id == id && is_active(department.status)),
            (OrgKind::Position, Some(Selection::Position(id))) => self
                .positions
                .iter()
                .any(|position| position.id == id && is_active(position.status)),
            (OrgKind::Grade, Some(Selection::Grade(id))) => self
                .grades
                .iter()
                .any(|grade| grade.id == id && is_active(grade.status)),
            _ => false,
        };
        (self.selected_kind() == Some(kind), active)
    }

    /// 针对"选中的那一行"的两个操作：修改、停用或启用。没有选中这一种档案时变灰。
    ///
    /// `part` 用来说明两个按钮的元素编号（unit / department / right）。
    fn row_actions(&self, part: &'static str, kind: OrgKind, cx: &mut Context<Self>) -> AnyElement {
        let (selected, active) = self.selection_state(kind);
        div()
            .h_flex()
            .items_center()
            .gap_1()
            .flex_shrink_0()
            .child(
                inline_button(ElementId::from(format!("org-edit-{part}")))
                    .label("修改")
                    .disabled(!selected)
                    .on_click(cx.listener(|this, _, window, cx| this.open_edit(window, cx))),
            )
            .child(
                inline_button(ElementId::from(format!("org-toggle-{part}")))
                    .label(if active { "停用" } else { "启用" })
                    .disabled(!selected)
                    .on_click(cx.listener(|this, _, window, cx| this.toggle_status(window, cx))),
            )
            .into_any_element()
    }

    /// 一张表上面的小标题行：左边是名称和数量，右边是针对选中一行的"修改 / 停用"。
    fn section_bar(
        &self,
        title: &'static str,
        count: usize,
        part: &'static str,
        kind: OrgKind,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = cx.theme().clone();
        div()
            .id(ElementId::from(format!("org-section-{part}")))
            .test_support()
            .h_flex()
            .items_center()
            .justify_between()
            .gap_2()
            .px_4()
            .pt_3()
            .pb_1()
            .flex_shrink_0()
            .child(
                div()
                    .h_flex()
                    .items_baseline()
                    .gap_2()
                    .child(div().text_sm().font_semibold().child(title))
                    .child(
                        div()
                            .text_xs()
                            .text_color(theme.muted_foreground)
                            .child(format!("{count} 个")),
                    ),
            )
            .child(self.row_actions(part, kind, cx))
            .into_any_element()
    }

    /// 左侧卡片：标题行右边是两个"新增"；单位表、部门表各有一条小标题行，"修改 / 停用"跟着各自的表。
    ///
    /// 以前四个按钮挤在标题下面的一行里，既放不下，"修改 / 启用"也看不出是针对单位还是针对部门。
    fn render_left_card(&self, cx: &mut Context<Self>) -> AnyElement {
        let subtitle = format!(
            "共 {} 个单位 · {} 个部门",
            self.units.len(),
            self.ordered.len()
        );
        // 规范约定：新增类操作在右上。单位通常只有一个，"新增单位"是次要操作，排在"新增部门"左边
        let adds = div()
            .h_flex()
            .items_center()
            .gap_2()
            .flex_shrink_0()
            .child(standard_button("org-add-unit").label("新增单位").on_click(
                cx.listener(|this, _, window, cx| this.open_add(OrgKind::Unit, window, cx)),
            ))
            .child(
                standard_button("org-add-department")
                    .primary()
                    .label("新增部门")
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.open_add(OrgKind::Department, window, cx)
                    })),
            );
        widgets::card(cx)
            .w(SIDE_WIDTH)
            .flex_shrink_0()
            .h_full()
            .child(widgets::card_header_actions(
                "单位与部门",
                Some(subtitle.into()),
                adds,
                cx,
            ))
            .when_some(self.load_error.clone(), |card, error| {
                card.child(widgets::error_banner(&error, cx))
            })
            .child(self.section_bar("单位", self.units.len(), "unit", OrgKind::Unit, cx))
            .child(
                div()
                    .h(UNIT_LIST_HEIGHT)
                    .flex_shrink_0()
                    .child(grid::host(&self.unit_table, &cx.entity())),
            )
            .child(self.section_bar(
                "部门",
                self.ordered.len(),
                "department",
                OrgKind::Department,
                cx,
            ))
            .child(grid::host(&self.department_table, &cx.entity()))
            .into_any_element()
    }

    /// 右侧卡片：页签和"新增"在同一行，下面一条小标题行放着针对选中一行的"修改 / 停用"。
    fn render_right_card(&self, cx: &mut Context<Self>) -> AnyElement {
        let kind = self.tab_kind();
        let count = match self.tab {
            OrgTab::Positions => self.positions.len(),
            OrgTab::Grades => self.grades.len(),
        };
        widgets::card(cx)
            .flex_1()
            .min_w_0()
            .h_full()
            .child(
                div()
                    .h_flex()
                    .items_center()
                    .justify_between()
                    .gap_3()
                    .px_4()
                    .pt_2()
                    .flex_shrink_0()
                    .child(
                        div().flex_1().min_w_0().child(
                            TabBar::new("org-tabs")
                                .underline()
                                .child(Tab::new().label("职务"))
                                .child(Tab::new().label("职级"))
                                .selected_index(match self.tab {
                                    OrgTab::Positions => 0,
                                    OrgTab::Grades => 1,
                                })
                                .on_click(cx.listener(|this, index: &usize, _, cx| {
                                    this.set_tab(*index == 0, cx)
                                })),
                        ),
                    )
                    .child(
                        standard_button("org-add-right")
                            .primary()
                            .label(format!("新增{}", kind.label()))
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.open_add(kind, window, cx)
                            })),
                    ),
            )
            .child(self.section_bar(kind.label(), count, "right", kind, cx))
            .child(grid::host(&self.archive_table, &cx.entity()))
            .into_any_element()
    }
}

impl Render for OrganizationPage {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .v_flex()
            .size_full()
            .gap_4()
            .child(widgets::page_header(
                "组织与岗位",
                "单位、部门、职务、职级在这里维护一次，所有下拉和报表都引用它。不用的档案停用，不删除。",
                cx,
            ))
            .child(
                // h_flex 默认把子元素纵向居中而不是撑满，两张卡片要自己要满高度
                div()
                    .h_flex()
                    .flex_1()
                    .min_h_0()
                    .min_w_0()
                    .gap_3()
                    .child(self.render_left_card(cx))
                    .child(self.render_right_card(cx)),
            )
    }
}
