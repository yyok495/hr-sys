//! 批量登记参保的向导（一个对话框的内容，"先看后写"的做法照批量调整缴费基数）。
//!
//! 三步：选择范围（部门多选，可再按姓名或工号挑人；险种、参保状态、起始月份、说明）→ 预览核对
//! （逐人逐险种"新增 / 跳过（原因）"）→ 完成（报告）。中途取消不写库；写入被拒（预览之后有人
//! 改过参保信息）时把服务层的话留在预览这一步，让人重新预览。
//!
//! 服务层用 [`hr_app::pay::view::EnrollBatchPlan`] 的"先看后写"契约：预览的行原样放进
//! `expected` 再写入，写入前逐行核对。向导只收集输入和摆结果；跳过谁、为什么跳过，都是服务层定的。
//! 写入完成碰一下数据登记处（[`DataHub`]），参保信息页和别的页面重新取数。

use std::sync::Arc;

use gpui_kit::component::WindowExt;
use gpui_kit::component::button::{ButtonVariants as _, Toggle, ToggleGroup};
use gpui_kit::component::dialog::DialogFooter;
use gpui_kit::component::form::{Form, field};
use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::component::stepper::{Stepper, StepperItem};
use gpui_kit::component::table::TableState;
use gpui_kit::component::{ActiveTheme, Disableable as _, Sizable as _, Size, StyledExt as _};
use gpui_kit::{
    AnyElement, App, AppContext, Context, ElementId, Entity, InteractiveElement as _, IntoElement,
    ParentElement as _, Render, Styled, TestSupportExt, Window, div, px,
};

use hr_app::pay::view::{
    EnrollBatchAction, EnrollBatchPlan, EnrollBatchPreview, EnrollBatchReport, EnrollBatchRow,
};
use hr_app::{EmployeeFilter, HrService};
use hr_domain::dates::YearMonth;
use hr_domain::pay_model::{EnrollStatus, SocialKind};

use crate::grid::{self, GridCell, GridColumn, TagKind};
use crate::metrics::standard_button;
use crate::support::{
    DataHub, MonthFieldState, PickMany, PickManyFooter, choice_field, content_changed, month_field,
    pick_many_field, text_input,
};
use crate::widgets;

use super::form::{PersonOption, person_option, status_options};

/// 对话框的宽度（表单和预览表都要放得下）。
const DIALOG_WIDTH: gpui_kit::Pixels = px(780.);
/// 给对话框的标题、底部按钮和上下的边距留出的高度
/// （和 `support::form_dialog` 里的 `DIALOG_CHROME_HEIGHT` 是同一个约数，那个常量没有公开）。
const DIALOG_CHROME_HEIGHT: f32 = 180.;

/// 预览表的列：姓名、工号、险种、处置、说明。基准宽度之和 668px，在 780px 宽的对话框里放得下。
const PREVIEW_COLUMNS: [GridColumn; 5] = [
    GridColumn::new("name", "姓名", 90.),
    GridColumn::new("employee_no", "工号", 84.),
    GridColumn::new("kind", "险种", 96.),
    GridColumn::new("action", "处置", 68.),
    GridColumn::new("note", "说明", 330.),
];

/// 向导的三步。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Step {
    /// 选择范围和登记内容。
    Scope,
    /// 预览核对。
    Preview,
    /// 完成。
    Done,
}

impl Step {
    /// 步骤条里的序号。
    fn index(self) -> usize {
        self as usize
    }

    /// 步骤条里被点的那一项是哪一步；越界当作最后一步。
    fn from_index(index: usize) -> Self {
        match index {
            0 => Step::Scope,
            1 => Step::Preview,
            _ => Step::Done,
        }
    }
}

/// 步骤条里的三步标题（序号是步骤条自己画的，标题里不写"第几步"）。
const STEP_TITLES: [&str; 3] = ["选择范围", "预览核对", "完成"];

/// 险种六个格的元素编号前缀：完整编号是 `{前缀}{险种编码}`。
const KIND_TOGGLE_PREFIX: &str = "se-batch-kind-";

/// 批量登记参保的向导。
pub struct EnrollBatchWizard {
    /// 服务层句柄：预览、写入都经它。
    service: Arc<HrService>,
    /// 数据变更登记处：写入之后碰它一下，参保信息页和别的页面重新取数。
    hub: Entity<DataHub>,
    /// 现在停在哪一步。
    step: Step,
    /// 全部在册的员工（打开时取一次；范围从它里面筛）。
    people: Vec<PersonOption>,
    /// 部门多选的选项（编号和名称，顺序与多选框一致）；从多选框里翻名称用。
    department_names: Vec<(String, String)>,
    /// 部门多选。
    departments: PickMany,
    /// 按姓名或工号再挑（关键字；空是不过滤）。
    search: Entity<InputState>,
    /// 选中的险种（多选，至少一个）。
    kinds: Vec<SocialKind>,
    /// 登记成什么参保状态。
    status: crate::support::Choice,
    /// 新一段的起始月份。
    start: Entity<MonthFieldState>,
    /// 写进每一段的说明。
    note: Entity<InputState>,
    /// 预览核对的结果；还没预览、或回到上一步改了范围时是 `None`。
    preview: Option<EnrollBatchPreview>,
    /// 写入的结果；有值就是做完了。
    report: Option<EnrollBatchReport>,
    /// 这一步的问题说明（险种没选、范围没人、写入被拒……）：红字留在画面里，不弹窗。
    problem: Option<String>,
    /// 预览表。
    table: Entity<TableState<grid::GridTable>>,
}

impl EnrollBatchWizard {
    /// 打开向导，返回它的实体（打开它的页面留着这个句柄给界面测试读状态）。
    pub fn open(
        service: Arc<HrService>,
        hub: &Entity<DataHub>,
        window: &mut Window,
        cx: &mut App,
    ) -> Entity<Self> {
        let wizard = cx.new(|cx| Self::new(service, hub, window, cx));
        let body = wizard.clone();
        window.open_dialog(cx, move |dialog, window, cx| {
            // 内容区定高：预览的表才拿得到高度（表格不能放在限高滚动的容器里）
            let height = window.bounds().size.height - px(DIALOG_CHROME_HEIGHT);
            dialog
                .title("批量登记参保")
                .w(DIALOG_WIDTH)
                .child(
                    div()
                        .id("se-batch-body")
                        .test_support()
                        .h(height)
                        .child(body.clone()),
                )
                .footer(footer(&body, cx))
        });
        wizard
    }

    fn new(
        service: Arc<HrService>,
        hub: &Entity<DataHub>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        // 部门下拉的选项：全部启用的部门
        let department_options = match service.departments() {
            Ok(list) => list
                .iter()
                .filter(|item| item.status == hr_app::ItemStatus::Active)
                .map(|item| (item.id.0.to_string(), item.name.clone()))
                .collect::<Vec<_>>(),
            Err(_) => Vec::new(),
        };
        // 范围从在册的员工里筛（不含已作废的：给作废的人登记参保没有意义）
        let people = match service.employees(&EmployeeFilter::default()) {
            Ok(list) => list
                .iter()
                .filter(|row| !row.voided)
                .map(|row| person_option(row.id, &row.name, &row.employee_no, &row.department))
                .collect(),
            Err(_) => Vec::new(),
        };
        let departments = PickMany::new(&department_options, window, cx)
            .placeholder("请选择部门，可输入关键字查找");
        let search =
            cx.new(|cx| InputState::new(window, cx).placeholder("再按姓名或工号挑人，可留空"));
        cx.subscribe_in(&search, window, |this, _, event: &InputEvent, _, cx| {
            if content_changed(event) {
                this.clear_problem(cx);
            }
        })
        .detach();
        let status = crate::support::Choice::new(
            &status_options(),
            Some(EnrollStatus::Own.as_str()),
            window,
            cx,
        );
        let start_input = cx.new(|cx| InputState::new(window, cx).placeholder("YYYY-MM"));
        let start = cx.new(|_| MonthFieldState::wrap(start_input.clone()));
        // 从年历里选中一个月是程序填值，不发输入框的事件；盯着年月栏的实体清提示
        cx.observe_in(&start, window, |this, _, _, cx| this.clear_problem(cx))
            .detach();
        let note = cx.new(|cx| InputState::new(window, cx).placeholder("写进每一段的说明，可留空"));
        cx.subscribe_in(&note, window, |this, _, event: &InputEvent, _, cx| {
            if content_changed(event) {
                this.clear_problem(cx);
            }
        })
        .detach();
        let table = grid::new_table(PREVIEW_COLUMNS.to_vec(), false, window, cx);
        // 默认把六个险种全选上：多数时候是"全部险种一起登记"，点掉不要的比逐个点上来快
        let kinds: Vec<SocialKind> = SocialKind::ALL.to_vec();
        Self {
            service,
            hub: hub.clone(),
            step: Step::Scope,
            people,
            department_names: department_options,
            departments,
            search,
            kinds,
            status,
            start,
            note,
            preview: None,
            report: None,
            problem: None,
            table,
        }
    }

    fn clear_problem(&mut self, cx: &mut Context<Self>) {
        if self.problem.is_some() {
            self.problem = None;
            cx.notify();
        }
    }

    /// 范围里的人：选中的部门（一个都没选时范围是空的），再按姓名或工号的关键字筛。
    ///
    /// 部门按名称比（多选框里选的是编号，这里翻回编号对应的名称；部门名称的匹配照员工列表
    /// `EmployeeFilter::department` 的既有做法）。
    pub fn scope_people(&self, cx: &App) -> Vec<&PersonOption> {
        let chosen: Vec<String> = self
            .departments
            .values(cx)
            .into_iter()
            .filter_map(|code| {
                self.department_names
                    .iter()
                    .find(|(found, _)| *found == code)
                    .map(|(_, name)| name.clone())
            })
            .collect();
        if chosen.is_empty() {
            return Vec::new();
        }
        let keyword = self.search.read(cx).value().trim().to_lowercase();
        self.people
            .iter()
            .filter(|person| {
                chosen.contains(&person.department)
                    && (keyword.is_empty()
                        || person.name.to_lowercase().contains(&keyword)
                        || person.employee_no.to_lowercase().contains(&keyword))
            })
            .collect()
    }

    /// 读范围这一步的输入，组一个还没带预览结果的计划。有问题时返回一句话。
    fn draft_plan(&self, cx: &App) -> Result<EnrollBatchPlan, String> {
        let start = YearMonth::parse(self.start.read(cx).input().read(cx).value().trim());
        let Some(start) = start else {
            return Err("请填写起始月份，写成 2026-03 这样的年月".to_string());
        };
        if self.kinds.is_empty() {
            return Err("请至少选一个险种：点险种那一行的小格子勾选".to_string());
        }
        let employees: Vec<hr_app::EmployeeId> =
            self.scope_people(cx).into_iter().map(|p| p.id).collect();
        if employees.is_empty() {
            return Err("登记范围里没有人：请先选部门，再按需要用关键字挑人".to_string());
        }
        Ok(EnrollBatchPlan {
            employees,
            kinds: self.kinds.clone(),
            status: self
                .status
                .code(cx)
                .and_then(|code| EnrollStatus::from_text(&code))
                .unwrap_or(EnrollStatus::Own),
            start_month: start,
            note: self.note.read(cx).value().trim().to_string(),
            expected: Vec::new(),
        })
    }

    /// "预览"：对服务层先看一遍（不写库）。有问题时红字留在这一步。
    pub fn run_preview(&mut self, _window: &mut Window, cx: &mut Context<Self>) {
        self.problem = None;
        let plan = match self.draft_plan(cx) {
            Ok(plan) => plan,
            Err(problem) => {
                self.problem = Some(problem);
                cx.notify();
                return;
            }
        };
        match self.service.preview_enroll_batch(&plan) {
            Ok(preview) => {
                let rows = preview.rows.clone();
                self.preview = Some(preview);
                self.step = Step::Preview;
                grid::show_rows(&self.table, preview_rows(&rows), cx);
            }
            Err(error) => self.problem = Some(error.to_string()),
        }
        cx.notify();
    }

    /// "写入"：把预览的行原样带回给服务层核对后写入。成功后到"完成"这一步并通知别的页面；
    /// 被拒（预览之后有人改过参保信息）时红字留在预览这一步。
    pub fn confirm(&mut self, _window: &mut Window, cx: &mut Context<Self>) {
        let Some(preview) = self.preview.clone() else {
            return;
        };
        let plan = match self.draft_plan(cx) {
            Ok(plan) => plan,
            Err(problem) => {
                self.problem = Some(problem);
                cx.notify();
                return;
            }
        };
        let plan = EnrollBatchPlan {
            expected: preview.rows,
            ..plan
        };
        match self.service.enroll_batch(&plan) {
            Ok(report) => {
                self.report = Some(report);
                self.step = Step::Done;
                self.hub.update(cx, |hub, cx| hub.touch(cx));
            }
            Err(error) => self.problem = Some(error.to_string()),
        }
        cx.notify();
    }

    /// 步骤条点回走过的步骤：只能回"选择范围"，回去了预览不算数（要重新预览）。
    fn jump_to(&mut self, step: Step, _window: &mut Window, cx: &mut Context<Self>) {
        if self.step == Step::Done || step == Step::Done {
            return;
        }
        if step == Step::Scope {
            self.preview = None;
            self.step = Step::Scope;
            self.clear_problem(cx);
        }
    }

    /// 关掉向导。没写入的任何时候关掉都不写库（对话框归窗口管，这里只是按钮的落点）。
    pub fn close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        window.close_dialog(cx);
    }

    /// 选中的险种（界面测试用）。
    pub fn kinds(&self) -> &[SocialKind] {
        &self.kinds
    }

    /// 程序里改选中的险种（界面测试用，不发事件）。
    pub fn set_kinds(
        &mut self,
        kinds: &[SocialKind],
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.kinds = kinds.to_vec();
        self.clear_problem(cx);
        cx.notify();
    }

    /// 程序里改选中的部门（界面测试用；`PickMany::set_values` 不发事件）。
    pub fn set_departments(
        &mut self,
        codes: &[String],
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.departments.set_values(codes, window, cx);
        self.clear_problem(cx);
        cx.notify();
    }

    /// 程序里填关键字（界面测试用）。
    pub fn set_search(&mut self, text: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.search.update(cx, |input, cx| {
            input.set_value(text.to_string(), window, cx)
        });
        self.clear_problem(cx);
    }

    /// 程序里选参保状态（界面测试用）。
    pub fn set_status(&mut self, code: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.status.select(code, window, cx);
        self.clear_problem(cx);
    }

    /// 程序里填起始月份（界面测试用）。
    pub fn set_start(&mut self, text: &str, window: &mut Window, cx: &mut Context<Self>) {
        let input = self.start.read(cx).input().clone();
        input.update(cx, |input, cx| {
            input.set_value(text.to_string(), window, cx)
        });
        self.clear_problem(cx);
    }

    /// 程序里填说明（界面测试用）。
    pub fn set_note(&mut self, text: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.note.update(cx, |input, cx| {
            input.set_value(text.to_string(), window, cx)
        });
        self.clear_problem(cx);
    }

    /// 此刻停在哪一步（界面测试用）。
    pub fn step(&self) -> Step {
        self.step
    }

    /// 预览核对的结果（界面测试用）。
    pub fn preview(&self) -> Option<&EnrollBatchPreview> {
        self.preview.as_ref()
    }

    /// 写入的结果（界面测试用）。
    pub fn report(&self) -> Option<&EnrollBatchReport> {
        self.report.as_ref()
    }

    /// 这一步的问题说明（界面测试用）。
    pub fn problem(&self) -> Option<&str> {
        self.problem.as_deref()
    }

    // --- 各步的内容 ---------------------------------------------------------------

    fn render_scope(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let entity = cx.entity();
        let kinds_row = ToggleGroup::new("se-batch-kinds")
            .accessibility_label("险种，可多选")
            .with_size(Size::Medium)
            .on_click(move |checks: &Vec<bool>, _window, cx| {
                // 组里每一格自己的点击回调会被组覆盖；回调拿到整组勾选状态。
                // 点已勾上的格会把勾清掉，全 false 时保持原样（至少留一个险种）
                if checks.iter().all(|checked| !checked) {
                    return;
                }
                entity.update(cx, |wizard, cx| {
                    wizard.kinds = SocialKind::ALL
                        .iter()
                        .copied()
                        .zip(checks.iter())
                        .filter(|(_, checked)| **checked)
                        .map(|(kind, _)| kind)
                        .collect();
                    wizard.clear_problem(cx);
                });
            })
            .children(SocialKind::ALL.iter().map(|kind| {
                Toggle::new(ElementId::from(format!(
                    "{KIND_TOGGLE_PREFIX}{}",
                    kind.as_str()
                )))
                .label(kind.label())
                .checked(self.kinds.contains(kind))
            }));
        let note = self.note.clone();
        let problem = self.problem.clone();
        // 范围这一步是固定的几栏，装得进对话框的内容区（定高），不用滚动
        div()
            .id("se-batch-scope")
            .test_support()
            .flex_1()
            .min_h_0()
            .child(
                div()
                    .flex_shrink_0()
                    .v_flex()
                    .gap_4()
                    .p_4()
                    .child(
                        Form::new()
                            .columns(2)
                            .child(
                                pick_many_field(
                                    "se-batch-departments",
                                    "登记范围（部门，可多选）",
                                    &self.departments,
                                    true,
                                    false,
                                    None,
                                    Some(&PickManyFooter {
                                        select_all_id: "se-batch-dept-all",
                                        select_all_text: "全选",
                                        clear_id: "se-batch-dept-clear",
                                        clear_text: "清空",
                                    }),
                                )
                                .col_span(2),
                            )
                            .child(
                                field()
                                    .label("险种（可多选）")
                                    .required(true)
                                    .child(kinds_row)
                                    .col_span(2),
                            )
                            .child(choice_field(
                                "se-batch-status",
                                "参保状态",
                                &self.status,
                                None,
                            ))
                            .child(month_field(
                                "se-batch-start",
                                "自（起始缴费月份）",
                                &self.start,
                                true,
                                None,
                                cx,
                            ))
                            .child(
                                field()
                                    .label("说明（写进每一段）")
                                    .child(text_input(&note, "se-batch-note", false, cx))
                                    .col_span(2),
                            ),
                    )
                    .children(problem.map(|problem| {
                        widgets::problem_line("se-batch-problem", &problem, cx).into_any_element()
                    })),
            )
            .into_any_element()
    }

    /// 预览这一步：汇总一句（将新增、跳过各多少段）、逐人逐险种的表、有问题的红字。
    fn render_preview(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme().clone();
        let summary = self
            .preview
            .as_ref()
            .map(|preview| {
                format!(
                    "共 {} 行：将新增 {} 段，跳过 {} 段（已登记的）· 涉及 {} 人",
                    preview.rows.len(),
                    preview.added,
                    preview.skipped,
                    preview.employees
                )
            })
            .unwrap_or_default();
        let problem = self.problem.clone();
        let table = self.table.clone();
        let entity = cx.entity();
        div()
            .id("se-batch-preview")
            .test_support()
            .flex_1()
            .min_h_0()
            .v_flex()
            .p_4()
            .gap_2()
            .child(
                div()
                    .id("se-batch-summary")
                    .test_support()
                    .text_xs()
                    .text_color(theme.muted_foreground)
                    .child(summary),
            )
            .children(problem.map(|problem| {
                widgets::problem_line("se-batch-problem", &problem, cx).into_any_element()
            }))
            // 预览的表直接放在定高的内容区里（`grid::host` 自带撑满高度），外面不再套容器
            .child(grid::host(&table, &entity))
            .into_any_element()
    }

    /// 完成这一步：写入的报告和一句说明。
    fn render_done(&self, cx: &App) -> AnyElement {
        let theme = cx.theme().clone();
        let lines = match self.report.as_ref() {
            Some(report) => vec![
                format!(
                    "已写入：新增 {} 段，跳过 {} 段（已登记的）· 涉及 {} 人 · 自 {} 起",
                    report.added,
                    report.skipped,
                    report.employees,
                    report.start_month.display()
                ),
                "这次批量登记（含说明）记进操作日志。参保信息页的列表已经是登记之后的数据。"
                    .to_string(),
            ],
            None => vec![String::new()],
        };
        div()
            .id("se-batch-done")
            .test_support()
            .flex_1()
            .min_h_0()
            .v_flex()
            .gap_2()
            .p_4()
            .children(
                lines
                    .into_iter()
                    .map(|line| div().text_sm().text_color(theme.foreground).child(line)),
            )
            .into_any_element()
    }

    fn render_step(&mut self, cx: &mut Context<Self>) -> AnyElement {
        match self.step {
            Step::Scope => self.render_scope(cx),
            Step::Preview => self.render_preview(cx),
            Step::Done => self.render_done(cx),
        }
    }
}

impl Render for EnrollBatchWizard {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let me = cx.entity().downgrade();
        // 步骤条可以点回走过的步骤；做完之后不再让人回去
        let stepper = Stepper::new("se-batch-steps")
            .selected_index(self.step.index())
            .items(
                STEP_TITLES
                    .iter()
                    .map(|title| StepperItem::new().child(*title)),
            )
            .disabled(self.report.is_some())
            .on_click(move |step, window, cx| {
                let _ = me.update(cx, |wizard, cx| {
                    wizard.jump_to(Step::from_index(*step), window, cx)
                });
            });
        div()
            .id("se-batch-wizard")
            .test_support()
            .size_full()
            .v_flex()
            .gap_3()
            .p_4()
            .child(div().flex_shrink_0().child(stepper))
            .child(self.render_step(cx))
    }
}

/// 对话框底部的一行按钮：每一步不一样。写入没有后台阶段（毫秒级），不用 loading 态；
/// "预览""确认写入"的可用性由它们自己的处理函数校验把关（校验不过红字留在画面里）。
fn footer(wizard: &Entity<EnrollBatchWizard>, cx: &App) -> DialogFooter {
    let step = wizard.read(cx).step;
    let wizard = wizard.clone();
    let mut footer = DialogFooter::new();
    match step {
        Step::Scope => footer.extend([
            footer_button(
                "se-batch-cancel",
                "取消",
                false,
                true,
                wizard.clone(),
                EnrollBatchWizard::close,
            ),
            footer_button(
                "se-batch-preview",
                "预览",
                true,
                true,
                wizard.clone(),
                EnrollBatchWizard::run_preview,
            ),
        ]),
        Step::Preview => footer.extend([
            footer_button("se-batch-back", "上一步", false, true, wizard.clone(), back),
            footer_button(
                "se-batch-confirm",
                "确认写入",
                true,
                true,
                wizard,
                EnrollBatchWizard::confirm,
            ),
        ]),
        Step::Done => footer.extend([footer_button(
            "se-batch-close",
            "关闭",
            false,
            true,
            wizard,
            EnrollBatchWizard::close,
        )]),
    }
    footer
}

/// "上一步"：回到选择范围（预览不算数了）。
fn back(wizard: &mut EnrollBatchWizard, window: &mut Window, cx: &mut Context<EnrollBatchWizard>) {
    wizard.jump_to(Step::Scope, window, cx);
}

/// 底部的一个按钮：点了回到向导的 `action` 上。`primary` 是主操作（实心的那一种）；
/// `enabled` 为假时是灰的。
fn footer_button(
    id: &'static str,
    label: &'static str,
    primary: bool,
    enabled: bool,
    wizard: Entity<EnrollBatchWizard>,
    action: fn(&mut EnrollBatchWizard, &mut Window, &mut Context<EnrollBatchWizard>),
) -> AnyElement {
    let button = standard_button(id).label(label);
    let button = if primary { button.primary() } else { button };
    button
        .disabled(!enabled)
        .on_click(move |_, window, cx| {
            wizard.update(cx, |wizard, cx| action(wizard, window, cx));
        })
        .into_any_element()
}

/// 预览表里的行，顺序同预览的行。
fn preview_rows(rows: &[EnrollBatchRow]) -> Vec<Vec<GridCell>> {
    rows.iter()
        .map(|row| {
            let (action, note) = match row.action {
                EnrollBatchAction::Add => (
                    GridCell::Tag(TagKind::Success, "新增".to_string()),
                    format!("自 {} 起一直有效", row.new_start.display()),
                ),
                EnrollBatchAction::Skip => (
                    GridCell::Tag(TagKind::Neutral, "跳过".to_string()),
                    row.skip_reason.clone().unwrap_or_default(),
                ),
            };
            vec![
                GridCell::text(row.name.clone()),
                GridCell::Mono(row.employee_no.clone()),
                GridCell::text(row.kind.label().to_string()),
                action,
                GridCell::Muted(note),
            ]
        })
        .collect()
}
