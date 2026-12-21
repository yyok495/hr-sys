//! 「组织与岗位」的新增 / 修改表单（对话框内容）：单位、部门、职务、职级共用一个表单，
//! 按种类显示各自用得上的项。

use gpui_kit::component::IndexPath;
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::form::{Form, field};
use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::component::select::{Select, SelectState};
use gpui_kit::component::{ActiveTheme, StyledExt};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    App, AppContext, Context, Entity, InteractiveElement, IntoElement, ParentElement, Render,
    Styled, TestSupportExt, Window, div, px,
};

use hr_app::{Department, DepartmentId, JobGrade, Position, Unit, UnitId};

use crate::metrics::CONTROL_HEIGHT;
use crate::support::{text_field, text_input};

/// 下拉里表示"没有"的那一项（没有上级部门、通用职级）。
pub(super) const NONE_OPTION: &str = "（无）";

/// 四种基础档案。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OrgKind {
    Unit,
    Department,
    Position,
    Grade,
}

impl OrgKind {
    pub(super) fn label(self) -> &'static str {
        match self {
            OrgKind::Unit => "单位",
            OrgKind::Department => "部门",
            OrgKind::Position => "职务",
            OrgKind::Grade => "职级",
        }
    }

    pub(super) fn name_label(self) -> &'static str {
        match self {
            OrgKind::Unit => "单位名称",
            OrgKind::Department => "部门名称",
            OrgKind::Position => "职务名称",
            OrgKind::Grade => "职级名称",
        }
    }

    fn code_hint(self) -> &'static str {
        match self {
            OrgKind::Position => "数据里实际保存的值；留空则按名称自动生成",
            OrgKind::Department => "留空则自动生成（D01、D02……）",
            OrgKind::Unit => "留空则自动生成（U01、U02……）",
            OrgKind::Grade => "例如 R7",
        }
    }
}

/// 建表单要的材料：要修改的那一条（新增时为 `None`）和各个下拉的选项。
pub(super) struct OrgFormInput<'a> {
    pub kind: OrgKind,
    pub unit: Option<&'a Unit>,
    pub department: Option<&'a Department>,
    pub position: Option<&'a Position>,
    pub grade: Option<&'a JobGrade>,
    pub units: &'a [Unit],
    pub departments: &'a [Department],
    /// 职级通道：编码和名称。
    pub tracks: &'a [(String, String)],
}

/// 表单里填的内容；必填项有没有填由页面检查。
pub(super) struct OrgValues {
    pub name: String,
    pub code: String,
    pub short_name: String,
    /// 排序框留空或不是数字时是 `None`。
    pub sort_order: Option<u32>,
    /// 排序框里的原文：空串表示留空，不是 `None` 又不是空串说明填的不是数字。
    pub sort_order_text: String,
    pub unit_id: Option<UnitId>,
    pub parent_id: Option<DepartmentId>,
    pub track: Option<String>,
    pub enabled: bool,
}

/// 新增或修改一条基础档案的表单。
pub(super) struct OrgForm {
    pub(super) kind: OrgKind,
    /// 正在修改的那一条的编号；新增时是 0。
    pub(super) id: i64,
    /// 修改前的排序值：排序框留空时沿用它。
    pub(super) old_sort_order: u32,
    name: Entity<InputState>,
    code: Entity<InputState>,
    short_name: Entity<InputState>,
    sort_order: Entity<InputState>,
    unit: Entity<SelectState<Vec<String>>>,
    parent: Entity<SelectState<Vec<String>>>,
    track: Entity<SelectState<Vec<String>>>,
    /// 三个下拉里"（无）"之后的各项，名称和编号一一对应。
    unit_ids: Vec<UnitId>,
    parent_ids: Vec<DepartmentId>,
    track_codes: Vec<String>,
    pub(super) enabled: bool,
    /// 按字段报的问题：字段名和说明，就地显示在输入框下面。
    pub(super) errors: Vec<(&'static str, String)>,
    /// 不属于某个字段的问题，显示在表单最下面。
    pub(super) problem: Option<String>,
}

impl OrgForm {
    pub(super) fn new(
        input: OrgFormInput<'_>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        // 按种类取出要修改的那一条的现值
        let (id, name, code, short_name, sort_order, unit_id, parent_id, track, enabled) =
            match input.kind {
                OrgKind::Unit => {
                    input
                        .unit
                        .map_or((0, "", "", "", 0, None, None, None, true), |unit| {
                            (
                                unit.id.0,
                                unit.name.as_str(),
                                unit.code.as_str(),
                                unit.short_name.as_str(),
                                unit.sort_order,
                                Some(unit.id),
                                None,
                                None,
                                unit.status == hr_app::ItemStatus::Active,
                            )
                        })
                }
                OrgKind::Department => input.department.map_or(
                    (0, "", "", "", 0, None, None, None, true),
                    |department| {
                        (
                            department.id.0,
                            department.name.as_str(),
                            department.code.as_str(),
                            "",
                            department.sort_order,
                            Some(department.unit_id),
                            department.parent_id,
                            None,
                            department.status == hr_app::ItemStatus::Active,
                        )
                    },
                ),
                OrgKind::Position => {
                    input
                        .position
                        .map_or((0, "", "", "", 0, None, None, None, true), |position| {
                            (
                                position.id.0,
                                position.name.as_str(),
                                position.code.as_str(),
                                "",
                                position.sort_order,
                                None,
                                None,
                                None,
                                position.status == hr_app::ItemStatus::Active,
                            )
                        })
                }
                OrgKind::Grade => {
                    input
                        .grade
                        .map_or((0, "", "", "", 0, None, None, None, true), |grade| {
                            (
                                grade.id.0,
                                grade.name.as_str(),
                                grade.code.as_str(),
                                "",
                                grade.sort_order,
                                None,
                                None,
                                grade.track.clone(),
                                grade.status == hr_app::ItemStatus::Active,
                            )
                        })
                }
            };
        let mut text = |value: &str, placeholder: &'static str, cx: &mut Context<Self>| {
            cx.new(|cx| {
                InputState::new(window, cx)
                    .default_value(value.to_string())
                    .placeholder(placeholder)
            })
        };
        let name = text(name, "必填", cx);
        let code = text(code, input.kind.code_hint(), cx);
        let short_name = text(short_name, "用在导出文件名的开头", cx);
        let sort_order = text(&sort_order.to_string(), "小的在前；留空排到最后", cx);

        // 下拉：第一项是"（无）"，其余按给出的顺序
        let unit_ids: Vec<UnitId> = input.units.iter().map(|unit| unit.id).collect();
        let unit_names = names_with_none(input.units.iter().map(|unit| unit.name.clone()));
        // 上级部门只列同名的第一个，免得下拉里出现两个一样的名字
        let mut parent_ids = Vec::new();
        let mut parent_names_raw = Vec::new();
        for department in input.departments {
            // 不能把自己设成自己的上级
            if input.kind == OrgKind::Department && department.id.0 == id {
                continue;
            }
            if parent_names_raw.contains(&department.name) {
                continue;
            }
            parent_names_raw.push(department.name.clone());
            parent_ids.push(department.id);
        }
        let parent_names = names_with_none(parent_names_raw);
        let track_codes: Vec<String> = input.tracks.iter().map(|(code, _)| code.clone()).collect();
        let track_names = names_with_none(input.tracks.iter().map(|(_, name)| name.clone()));

        let mut pick = |names: Vec<String>, selected: Option<usize>, cx: &mut Context<Self>| {
            cx.new(|cx| {
                let mut state = SelectState::new(names, Some(IndexPath::new(0)), window, cx);
                if let Some(ix) = selected {
                    state.set_selected_index(Some(IndexPath::new(ix + 1)), window, cx);
                }
                state
            })
        };
        // 新增部门时默认归第一个单位：所属单位是必选的，不让使用者停在"（无）"上
        let default_unit = (input.kind == OrgKind::Department && !unit_ids.is_empty()).then_some(0);
        let unit = pick(
            unit_names,
            unit_id
                .and_then(|id| unit_ids.iter().position(|found| *found == id))
                .or(default_unit),
            cx,
        );
        let parent = pick(
            parent_names,
            parent_id.and_then(|id| parent_ids.iter().position(|found| *found == id)),
            cx,
        );
        let track = pick(
            track_names,
            track.and_then(|code| track_codes.iter().position(|found| *found == code)),
            cx,
        );

        // 任何一项一改，上一次的问题提示就该消失（只认内容改动，光标移进移出不算）
        for state in [&name, &code, &short_name, &sort_order] {
            cx.subscribe_in(state, window, |this, _, event: &InputEvent, _, cx| {
                if !crate::support::content_changed(event) {
                    return;
                }
                if !this.errors.is_empty() || this.problem.is_some() {
                    this.errors.clear();
                    this.problem = None;
                    cx.notify();
                }
            })
            .detach();
        }
        Self {
            kind: input.kind,
            id,
            old_sort_order: sort_order_value(&input),
            name,
            code,
            short_name,
            sort_order,
            unit,
            parent,
            track,
            unit_ids,
            parent_ids,
            track_codes,
            enabled,
            errors: Vec::new(),
            problem: None,
        }
    }

    /// 表单里填的内容。
    pub(super) fn values(&self, cx: &App) -> OrgValues {
        let text = |state: &Entity<InputState>| state.read(cx).value().trim().to_string();
        // 选中的名称在"（无）"之后排第几，就是对应编号的下标
        let index = |state: &Entity<SelectState<Vec<String>>>| -> Option<usize> {
            let selected = state.read(cx).selected_value()?;
            (selected != NONE_OPTION).then(|| {
                state
                    .read(cx)
                    .selected_index(cx)
                    .map_or(0, |ix| ix.row.saturating_sub(1))
            })
        };
        OrgValues {
            name: text(&self.name),
            code: text(&self.code),
            short_name: text(&self.short_name),
            sort_order: text(&self.sort_order).parse().ok(),
            sort_order_text: text(&self.sort_order),
            unit_id: index(&self.unit).map(|ix| self.unit_ids[ix]),
            parent_id: index(&self.parent).map(|ix| self.parent_ids[ix]),
            track: index(&self.track).map(|ix| self.track_codes[ix].clone()),
            enabled: self.enabled,
        }
    }
}

/// 某个字段的问题说明。
fn error_for(errors: &[(&'static str, String)], key: &str) -> Option<String> {
    errors
        .iter()
        .find(|(name, _)| *name == key)
        .map(|(_, message)| message.clone())
}

/// 下拉的选项：第一项是"（无）"。
fn names_with_none(names: impl IntoIterator<Item = String>) -> Vec<String> {
    std::iter::once(NONE_OPTION.to_string())
        .chain(names)
        .collect()
}

/// 修改前的排序值（给"留空时沿用旧值"用）。
fn sort_order_value(input: &OrgFormInput<'_>) -> u32 {
    match input.kind {
        OrgKind::Unit => input.unit.map_or(0, |unit| unit.sort_order),
        OrgKind::Department => input
            .department
            .map_or(0, |department| department.sort_order),
        OrgKind::Position => input.position.map_or(0, |position| position.sort_order),
        OrgKind::Grade => input.grade.map_or(0, |grade| grade.sort_order),
    }
}

impl Render for OrgForm {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let creating = self.id == 0;
        let error = |key: &'static str| error_for(&self.errors, key);
        let dropdown = |state: &Entity<SelectState<Vec<String>>>| {
            div()
                .w(px(320.))
                .child(Select::new(state).h(CONTROL_HEIGHT))
        };
        // 编码一经使用不再修改，所以只有新增时（和随时可改的职务）才显示。
        // 出错时（职级必填、和已有档案重号）红字写在这个框下面，顶替平时的填写提示
        let code = (creating || self.kind == OrgKind::Position).then(|| {
            let code_error = error("code");
            field()
                .label(if self.kind == OrgKind::Grade {
                    "职级编码"
                } else {
                    "编码"
                })
                .description(self.kind.code_hint())
                .child(text_input(&self.code, "org-code", code_error.is_some(), cx))
                .when_some(code_error, |this, code_error| {
                    this.description_fn(move |_, cx| {
                        crate::widgets::problem_line(
                            crate::support::problem_id("org-code"),
                            &code_error,
                            cx,
                        )
                    })
                })
        });
        let mut form = Form::new()
            .child(text_field(
                "org-name",
                self.kind.name_label(),
                &self.name,
                true,
                error("name").as_deref(),
                cx,
            ))
            .children(code);
        match self.kind {
            OrgKind::Unit => {
                form = form.child(text_field(
                    "org-short-name",
                    "简称",
                    &self.short_name,
                    false,
                    None,
                    cx,
                ));
            }
            OrgKind::Department => {
                form = form
                    .child(
                        field()
                            .label("所属单位")
                            .required(true)
                            .child(dropdown(&self.unit)),
                    )
                    .child(
                        field()
                            .label("上级部门")
                            .description("一级部门选「（无）」")
                            .child(dropdown(&self.parent)),
                    );
            }
            OrgKind::Grade => {
                form = form.child(
                    field()
                        .label("职级通道")
                        .description("管理 / 非管理；通用职级选「（无）」")
                        .child(dropdown(&self.track)),
                );
            }
            OrgKind::Position => {}
        }
        form = form.child(text_field(
            "org-sort-order",
            "排序",
            &self.sort_order,
            false,
            error("sort_order").as_deref(),
            cx,
        ));
        div()
            .id("org-form")
            .test_support()
            .v_flex()
            .py_2()
            .child(form)
            .child(
                div().p_4().child(
                    Checkbox::new("org-enabled")
                        .label("启用（停用后不再出现在下拉里，已有数据照常显示原名称）")
                        .checked(self.enabled)
                        .on_click(cx.listener(|this, checked: &bool, _, cx| {
                            this.enabled = *checked;
                            cx.notify();
                        })),
                ),
            )
            .when_some(self.problem.clone(), |this, problem| {
                this.child(
                    div()
                        .px_4()
                        .text_sm()
                        .text_color(cx.theme().danger)
                        .child(problem),
                )
            })
    }
}
