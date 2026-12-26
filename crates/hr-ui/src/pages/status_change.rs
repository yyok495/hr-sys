//! 状态变动页：给一个人办理在岗状态的变化（入职、内退、待岗、复岗、离职、退休），
//! 或者状态不变、只调整部门、职务、职级、类别。每一次变动都写进展历和操作日志。
//!
//! 能变更为哪些状态由系统参数里的流转表决定。办理在对话框里完成：下半部分始终列出
//! "办理后"的结果，点"确认办理"才生效；服务层按字段报回的问题就地显示。

mod form;

use std::sync::Arc;

use gpui_kit::component::avatar::Avatar;
use gpui_kit::component::button::ButtonVariants as _;
use gpui_kit::component::description_list::{DescriptionItem, DescriptionList};
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::select::{Select, SelectEvent, SelectState};
use gpui_kit::component::{ActiveTheme, Disableable, IndexPath, Sizable, StyledExt, WindowExt};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, AppContext, Context, Entity, InteractiveElement, IntoElement, ParentElement,
    Render, Styled, TestSupportExt, Window, div, px,
};

use hr_app::{AppError, EmployeeDetail, EmployeeFilter, EmployeeId, HrService, StatusTarget};
use hr_domain::dates;
use hr_domain::model::codes;

use crate::grid::{self, TagKind};
use crate::metrics::{CONTROL_HEIGHT, standard_button};
use crate::pages::DetailTab;
use crate::support::{
    self, Bridge, DataHub, Go, Navigator, OrgOptions, SearchableNames, form_dialog,
    searchable_select,
};
use crate::widgets;
use form::{Change, ChangeForm, ChangeInput, ChangeKind};

/// 选人下拉的宽度。
const PEOPLE_WIDTH: gpui_kit::Pixels = px(400.);
/// 办理对话框的宽度：两栏输入，下面是"办理后"的说明。
const CHANGE_DIALOG_WIDTH: gpui_kit::Pixels = px(780.);

/// 状态变动页。
pub struct StatusChangePage {
    service: Arc<HrService>,
    hub: Entity<DataHub>,
    nav: Navigator,
    /// 选人的下拉（可搜索：按姓名、工号找），每一项是"姓名（工号）· 状态"。
    people: Entity<SelectState<SearchableNames>>,
    /// 下拉各项对应的员工编号。
    people_ids: Vec<EmployeeId>,
    selected: Option<EmployeeId>,
    /// 选中的人的档案；没选或读不出来时是 `None`。
    detail: Option<EmployeeDetail>,
    /// 这个人现在可以变更为哪些状态。
    targets: Vec<StatusTarget>,
    load_error: Option<String>,
    /// 此刻打开着的办理对话框；界面测试靠它往表单里填内容、读就地提示。
    open_form: Option<Entity<ChangeForm>>,
}

impl StatusChangePage {
    pub fn new(
        service: Arc<HrService>,
        hub: &Entity<DataHub>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let people = cx.new(|cx| searchable_select(Vec::new(), None, window, cx));
        cx.subscribe_in(
            &people,
            window,
            |this, _, _: &SelectEvent<SearchableNames>, _, cx| this.on_person_chosen(cx),
        )
        .detach();
        // 任何页面改了数据（登记了新人、办了变动……），人员清单和这个人的档案跟着变
        cx.observe_in(hub, window, |this, _, window, cx| this.reload(window, cx))
            .detach();

        let mut page = Self {
            service,
            hub: hub.clone(),
            nav: Navigator::default(),
            people,
            people_ids: Vec::new(),
            selected: None,
            detail: None,
            targets: Vec::new(),
            load_error: None,
            open_form: None,
        };
        page.reload(window, cx);
        page
    }

    /// 外壳建好之后登记跳转通道。
    pub fn connect_shell(&mut self, bridge: Bridge) {
        self.nav.connect(bridge);
    }

    /// 重新取人员清单和选中的人的档案。
    fn reload(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match self.service.employees(&EmployeeFilter::default()) {
            Ok(rows) => {
                self.load_error = None;
                self.people_ids = rows.iter().map(|row| row.id).collect();
                let names: Vec<String> = rows
                    .iter()
                    .map(|row| format!("{}（{}）· {}", row.name, row.employee_no, row.status))
                    .collect();
                self.people.update(cx, |select, cx| {
                    select.set_items(SearchableNames::new(names), window, cx)
                });
            }
            Err(error) => self.load_error = Some(error.to_string()),
        }
        self.load_person(cx);
    }

    /// 重新读选中的人：档案、可以变更为哪些状态。
    fn load_person(&mut self, cx: &mut Context<Self>) {
        let Some(id) = self.selected else {
            self.detail = None;
            self.targets.clear();
            cx.notify();
            return;
        };
        let loaded = self.service.employee_detail(id).and_then(|found| {
            found.ok_or_else(|| AppError::message("这名员工不存在，可能已经被作废"))
        });
        match loaded {
            Ok(detail) => {
                let status_code = detail.row.status_code.clone();
                self.targets = self
                    .service
                    .status_targets(&status_code)
                    .unwrap_or_default();
                self.detail = Some(detail);
            }
            Err(error) => {
                self.detail = None;
                self.targets.clear();
                self.load_error = Some(error.to_string());
            }
        }
        cx.notify();
    }

    fn on_person_chosen(&mut self, cx: &mut Context<Self>) {
        let ix = self.people.read(cx).selected_index(cx).map(|ix| ix.row);
        self.selected = ix.and_then(|ix| self.people_ids.get(ix).copied());
        self.load_person(cx);
    }

    /// 选中要办理的人（从员工档案的"办理状态变动"跳过来，界面测试也用）。
    pub fn pick(&mut self, id: EmployeeId, window: &mut Window, cx: &mut Context<Self>) {
        self.selected = Some(id);
        if let Some(ix) = self.people_ids.iter().position(|found| *found == id) {
            self.people.update(cx, |select, cx| {
                select.set_selected_index(Some(IndexPath::new(ix)), window, cx)
            });
        }
        self.load_person(cx);
    }

    // --- 办理 -----------------------------------------------------------------

    /// 打开"办理状态变动"的对话框。
    pub fn open_status(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.open_change(ChangeKind::Status, window, cx);
    }

    /// 打开"调整部门、职务、职级、类别"的对话框。
    pub fn open_adjust(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.open_change(ChangeKind::Adjust, window, cx);
    }

    fn open_change(&mut self, kind: ChangeKind, window: &mut Window, cx: &mut Context<Self>) {
        let Some(id) = self.selected else {
            support::warn("请先选择要办理的人", window, cx);
            return;
        };
        let employee = match self.service.employee(id) {
            Ok(Some(employee)) => employee,
            Ok(None) => {
                support::warn("这名员工不存在，可能已经被作废", window, cx);
                return;
            }
            Err(error) => {
                support::failure(error.to_string(), window, cx);
                return;
            }
        };
        if kind == ChangeKind::Status && self.targets.is_empty() {
            support::warn(
                "这个人现在的状态没有可以办理的变动。能变更为哪些状态在「系统管理 › 系统参数」的流转表里设置。",
                window,
                cx,
            );
            return;
        }
        let built = OrgOptions::load(&self.service, &employee.input).and_then(|org| {
            Ok((
                org,
                self.service.dict_options(codes::dict::CHANGE_TYPE)?,
                self.service.dict_options(codes::dict::DEPARTURE_REASON)?,
            ))
        });
        let (org, change_types, departure_reasons) = match built {
            Ok(built) => built,
            Err(error) => {
                support::failure(error.to_string(), window, cx);
                return;
            }
        };
        let status_name = self
            .detail
            .as_ref()
            .map_or(String::new(), |detail| detail.row.status.clone());
        let material = ChangeInput {
            kind,
            employee: &employee,
            status_name: &status_name,
            targets: &self.targets,
            departments: &org.departments,
            positions: &org.positions,
            grades: &org.grades,
            categories: &org.categories,
            departure_reasons: &departure_reasons,
            change_types: &change_types,
        };
        let form = cx.new(|cx| ChangeForm::new(material, window, cx));
        let page = cx.entity();
        let form_to_apply = form.clone();
        // 离职、退休、内退让这个人离开在岗的队伍，确认按钮是红色的；复职是回来，用普通的主按钮
        let title = form.read(cx).title();
        let rehire = title == "办理复职";
        self.open_form = Some(form.clone());
        form_dialog(
            title,
            CHANGE_DIALOG_WIDTH,
            &form,
            ("change-confirm", "确认办理", !rehire),
            move |window, cx| {
                page.update(cx, |page, cx| page.apply(&form_to_apply, window, cx));
            },
            window,
            cx,
        );
    }

    /// 点了"确认办理"：填的内容有问题时把原因写回表单就地显示，对话框不关。
    fn apply(&mut self, form: &Entity<ChangeForm>, window: &mut Window, cx: &mut Context<Self>) {
        let change = match form.read(cx).input(cx) {
            Ok(change) => change,
            Err(errors) => {
                form.update(cx, |form, cx| form.set_local_errors(errors, cx));
                return;
            }
        };
        let id = form.read(cx).employee();
        // 调整时一项都没改：直接在表单里说明，不交给服务层
        if let Change::Adjust { change, .. } = &change
            && change.department_id.is_none()
            && change.position_id.is_none()
            && change.job_grade_id.is_none()
            && change.category_code.is_none()
        {
            let message =
                "还没有改动任何一项：把部门、职务、职级或类别选成和现在不一样的，再办理。";
            form.update(cx, |form, cx| form.set_problem(message.to_string(), cx));
            return;
        }
        let result = match change {
            Change::Status {
                to,
                change_type,
                effective_date,
                reason,
                extra,
            } => self.service.apply_status_change(
                id,
                &to,
                change_type.as_deref(),
                effective_date,
                &reason,
                extra,
            ),
            Change::Adjust {
                change_type,
                effective_date,
                reason,
                change,
            } => {
                self.service
                    .apply_field_change(id, &change_type, effective_date, &reason, &change)
            }
        };
        match result {
            Ok(record) => {
                window.close_dialog(cx);
                self.open_form = None;
                self.hub.update(cx, |hub, cx| hub.touch(cx));
                self.reload(window, cx);
                // 清单里这个人的状态文字可能变了，重新按编号选中
                self.pick(id, window, cx);
                support::success(
                    format!(
                        "已办理：{}，生效 {}",
                        hr_app::describe_change(&record.before, &record.after),
                        dates::format_day(record.effective_date)
                    ),
                    window,
                    cx,
                );
            }
            // 服务层按字段报回的问题：写回表单
            Err(AppError::Issues(issues)) => {
                form.update(cx, |form, cx| form.set_issues(issues, cx));
            }
            Err(error) => form.update(cx, |form, cx| form.set_problem(error.to_string(), cx)),
        }
    }

    // --- 界面测试用的入口 -------------------------------------------------------

    /// 此刻选中的人（界面测试用）。
    pub fn selected(&self) -> Option<EmployeeId> {
        self.selected
    }

    /// 选中的人的档案（界面测试用）。
    pub fn detail(&self) -> Option<&EmployeeDetail> {
        self.detail.as_ref()
    }

    /// 选中的人可以变更为哪些状态的名称（界面测试用）。
    pub fn target_names(&self) -> Vec<String> {
        self.targets
            .iter()
            .map(|target| target.to_name.clone())
            .collect()
    }

    /// 选中的人的变动履历，一条一个标题（界面测试用）。
    pub fn history(&self) -> Vec<String> {
        self.detail
            .as_ref()
            .map(|detail| {
                detail
                    .changes
                    .iter()
                    .map(|record| record.title.clone())
                    .collect()
            })
            .unwrap_or_default()
    }

    /// 往此刻打开的办理表单里填一项（界面测试用）。
    pub fn fill(
        &mut self,
        field: &'static str,
        value: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(form) = &self.open_form {
            form.update(cx, |form, cx| form.fill(field, value, window, cx));
        }
    }

    /// 办理表单里某个字段此刻的问题说明（界面测试用）。
    pub fn problem_of(&self, field: &'static str, cx: &App) -> Option<String> {
        self.open_form
            .as_ref()
            .and_then(|form| form.read(cx).problem_of(field))
    }

    /// 办理表单里不属于某个字段的那条问题（界面测试用）。
    pub fn form_problem(&self, cx: &App) -> Option<String> {
        self.open_form
            .as_ref()
            .and_then(|form| form.read(cx).general_problem())
    }

    /// 办理表单里"办理后"的说明（界面测试用）。
    pub fn impact(&self, cx: &App) -> Vec<String> {
        self.open_form
            .as_ref()
            .map(|form| form.read(cx).impact(cx))
            .unwrap_or_default()
    }

    // --- 渲染 ---------------------------------------------------------------

    /// 上面的卡片：选人、办理按钮、这个人的现状。
    fn render_person(&self, cx: &mut Context<Self>) -> AnyElement {
        let has_targets = !self.targets.is_empty();
        let can_adjust = self.detail.as_ref().is_some_and(|detail| {
            hr_domain::status_flow::adjustment_allowed(&detail.row.status_code)
        });
        // 规范约定：新增类操作在右上。离职、退休的人办状态变动就是复职，按钮直接叫"办理复职"
        let rehire = self
            .detail
            .as_ref()
            .is_some_and(|detail| hr_domain::status_flow::is_departure(&detail.row.status_code));
        let actions = div()
            .h_flex()
            .items_center()
            .gap_2()
            .child(
                standard_button("change-open-status")
                    .primary()
                    .label(if rehire {
                        "办理复职…"
                    } else {
                        "办理状态变动…"
                    })
                    .disabled(!has_targets)
                    .when(!has_targets, |button| {
                        button.tooltip("这个人现在的状态没有可以办理的变动")
                    })
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.open_change(ChangeKind::Status, window, cx)
                    })),
            )
            .child(
                standard_button("change-open-adjust")
                    .label("调整部门、职务、职级、类别…")
                    .disabled(!can_adjust)
                    .when(!can_adjust, |button| {
                        button.tooltip("已离职、退休或未正式入职的人员不能再调整")
                    })
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.open_change(ChangeKind::Adjust, window, cx)
                    })),
            );
        let mut card = widgets::card(cx)
            .flex_shrink_0()
            .child(widgets::card_header_actions("状态变动", None, actions, cx))
            // 这页不是向导，但操作有先后：一行带序号的提示比一长句说明容易照着做
            .child(div().px_4().pb_3().child(widgets::steps_hint(
                &[
                    "在下面选择人员",
                    "点右上角的按钮，选要办的事",
                    "核对列出的结果，点「确认办理」才生效",
                ],
                cx,
            )))
            .child(
                div().px_4().pb_3().child(widgets::field(
                    "人员",
                    div().w(PEOPLE_WIDTH).child(
                        Select::new(&self.people)
                            .id("status-change-pick")
                            .placeholder("输入姓名或工号查找")
                            .h(CONTROL_HEIGHT),
                    ),
                    cx,
                )),
            )
            .when_some(self.load_error.clone(), |card, error| {
                card.child(widgets::error_banner(&error, cx))
            });
        if let Some(detail) = &self.detail {
            card = card.child(
                div()
                    .id("status-change-person")
                    .test_support()
                    .px_4()
                    .pb_4()
                    .v_flex()
                    .gap_3()
                    // 摘要行：选中的是谁、现在什么状态，一眼看得到（名字不能只在下面的下拉框里）
                    .child(person_summary(detail, cx))
                    .child(person_list(detail, &self.targets)),
            );
        }
        card.into_any_element()
    }

    /// 下面的卡片：这个人的变动履历，新的在前。
    fn render_history(&self, cx: &mut Context<Self>) -> AnyElement {
        let subtitle = match &self.detail {
            Some(detail) => format!("{} 的变动，共 {} 条", detail.row.name, detail.changes.len()),
            None => "选择一个人之后，这里按时间列出这个人的每一次变动".to_string(),
        };
        // 右上角：到员工档案里看这个人的完整档案（停在"履历"页签）
        let view = self.selected.map(|id| {
            div().h_flex().items_center().child(
                standard_button("change-open-archive")
                    .label("在员工档案里查看")
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.nav
                            .go(Go::Employee(id, DetailTab::Changes), window, cx)
                    })),
            )
        });
        let card = widgets::card(cx).flex_1().min_h_0().child(match view {
            Some(view) => widgets::card_header_actions("变动履历", Some(subtitle.into()), view, cx),
            None => widgets::card_header("变动履历", Some(subtitle.into()), cx),
        });
        match &self.detail {
            None => card.child(div().flex_1().child(widgets::nothing_here(
                "在上面选择一个人，这里显示这个人的每一次变动。",
                cx,
            ))),
            Some(detail) if detail.changes.is_empty() => card.child(
                div()
                    .flex_1()
                    .child(widgets::nothing_here("这个人还没有变动记录。", cx)),
            ),
            Some(detail) => card.child(
                div()
                    .id("status-change-history")
                    .test_support()
                    .flex_1()
                    .min_h_0()
                    .child(
                        div()
                            .px_4()
                            .child(
                                // 滚动容器里的内容禁止收缩，否则条目一多就被压扁裁掉
                                widgets::timeline(
                                    detail
                                        .changes
                                        .iter()
                                        .map(|record| {
                                            let reason = if record.reason.is_empty() {
                                                String::new()
                                            } else {
                                                format!("；原因：{}", record.reason)
                                            };
                                            // 撤销过的变动留着，标题上写明（撤销在员工档案的"履历"页签里办）
                                            let title = if record.voided {
                                                format!(
                                                    "{}（已撤销：{}）",
                                                    record.title, record.void_reason
                                                )
                                            } else {
                                                record.title.clone()
                                            };
                                            widgets::TimelineEntry {
                                                when: record.date.clone(),
                                                title,
                                                text: format!(
                                                    "{} · 经办人：{}{reason}",
                                                    record.description, record.operator
                                                ),
                                            }
                                        })
                                        .collect(),
                                    cx,
                                )
                                .flex_shrink_0(),
                            )
                            // 带滚动条的滚动容器（普通 overflow_y_scroll 不画滚动条）
                            .overflow_y_scrollbar(),
                    ),
            ),
        }
        .into_any_element()
    }
}

/// 选中的人的摘要行：头像、姓名、在岗状态，后面是工号和所在的部门、职务。
///
/// 名字不能只出现在上面的下拉框里：办变动之前要先确认"选的是谁"，这一行就是给人核对用的。
fn person_summary(detail: &EmployeeDetail, cx: &App) -> AnyElement {
    let theme = cx.theme().clone();
    let row = &detail.row;
    let status_kind = if row.status == "在岗" {
        TagKind::Success
    } else {
        TagKind::Neutral
    };
    div()
        .id("status-change-summary")
        .test_support()
        .h_flex()
        .items_center()
        .gap_3()
        .child(Avatar::new().name(row.name.clone()).with_size(px(40.)))
        .child(
            div()
                .v_flex()
                .gap_0p5()
                .child(
                    div()
                        .h_flex()
                        .items_center()
                        .gap_2()
                        .child(
                            div()
                                .text_size(px(16.))
                                .line_height(px(22.))
                                .font_semibold()
                                .child(row.name.clone()),
                        )
                        .child(grid::status_tag(status_kind, row.status.clone(), cx)),
                )
                .child(
                    div()
                        .text_sm()
                        .text_color(theme.muted_foreground)
                        .child(format!(
                            "{} · {} · {}",
                            row.employee_no, row.department, row.post
                        )),
                ),
        )
        .into_any_element()
}

/// 选中的人的现状：几项组织信息和可以变更为哪些状态。
fn person_list(detail: &EmployeeDetail, targets: &[StatusTarget]) -> DescriptionList {
    let row = &detail.row;
    let names: Vec<String> = targets
        .iter()
        .map(|target| target.to_name.clone())
        .collect();
    DescriptionList::horizontal()
        .columns(2)
        .label_width(px(96.))
        .bordered(false)
        .child(DescriptionItem::new("工号").value(row.employee_no.clone()))
        .child(DescriptionItem::new("在岗状态").value(row.status.clone()))
        .child(DescriptionItem::new("部门").value(row.department.clone()))
        .child(DescriptionItem::new("职务").value(row.post.clone()))
        .child(DescriptionItem::new("职级").value(row.level.clone()))
        .child(DescriptionItem::new("人员类别").value(row.category.clone()))
        .child(DescriptionItem::new("进入本公司").value(row.joined_company_on.clone()))
        .child(
            DescriptionItem::new("可以变更为").value(if names.is_empty() {
                "没有可办理的变动".to_string()
            } else {
                names.join("、")
            }),
        )
}

impl Render for StatusChangePage {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .v_flex()
            .size_full()
            .gap_4()
            .child(widgets::page_header(
                "状态变动",
                "入职、内退、待岗、复岗、离职、退休、复职，以及状态不变的部门、职务、职级、类别调整，都在这里办理；每一次变动都写进展历，最新的一次可以撤销。",
                cx,
            ))
            .child(self.render_person(cx))
            .child(self.render_history(cx))
    }
}
