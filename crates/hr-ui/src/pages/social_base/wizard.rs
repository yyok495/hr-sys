//! 批量调整缴费基数的向导：三步加完成——选范围、险种与基数、预览并写入、完成（二期第 2 步开发方案
//! 1.5"缴费基数页"一行：选范围 → 填数 → 预览 → 写入）。
//!
//! "先看后写"在服务层（`hr_app::pay::social`）：[`BaseBatchWizard::run_preview`] 把计划交给
//! `preview_base_batch`，逐人逐险种列出旧的一段怎么截止、新的一段怎么起、哪一行有问题；
//! 确认之后把预览的行原样放进 `BaseBatchPlan::expected` 调 `batch_adjust_bases`——写入前服务层
//! 重算一遍逐行核对，预览之后数据变了整批拒（提示"请重新预览"，向导自动按最新数据重做一份预览）。
//!
//! 带表格的对话框自己拼，不用 [`crate::support::form_dialog`]：它的内容区是限高滚动的，表格在里面
//! 拿不到高度（`AGENTS.md` 第 10 节）。内容区另起编号 `sbw-body`、高度取"窗口高度 − 180px"，里面是
//! 步骤条和这一步的内容；向导的根节点、内容区和各按钮的编号都带 `sbw-` 前缀（页面上的"批量调整…"
//! 按钮叫 `sb-batch`，向导叠在同一页上，名字不能撞）。
//!
//! 中途取消不写库：预览是只读的，只有"开始写入"那一下才调服务层的写用例。

use std::sync::Arc;

use gpui_kit::component::button::ButtonVariants as _;
use gpui_kit::component::combobox::ComboboxEvent;
use gpui_kit::component::dialog::DialogFooter;
use gpui_kit::component::form::Form;
use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::component::searchable_list::SearchableVec;
use gpui_kit::component::stepper::{Stepper, StepperItem};
use gpui_kit::component::table::{TableEvent, TableState};
use gpui_kit::component::{ActiveTheme, Disableable, StyledExt, WindowExt};
use gpui_kit::{
    AnyElement, App, AppContext, Context, Entity, InteractiveElement, IntoElement, ParentElement,
    Pixels, Render, StatefulInteractiveElement as _, Styled, TestSupportExt, Window, div, px,
};

use hr_app::pay::view::{BaseBatchPlan, BaseBatchPreview, BaseBatchReport, BaseBatchRow};
use hr_app::{EmployeeId, HrService};
use hr_domain::dates::YearMonth;
use hr_domain::money::parse_cents;
use hr_domain::pay_model::SocialKind;

use crate::grid::{self, GridCell, GridColumn, GridTable};
use crate::metrics::standard_button;
use crate::nav::Page;
use crate::support::{self, DataHub, Go, MonthFieldState, Navigator, PickMany, PickManyFooter};
use crate::widgets;

use super::view::PersonOption;

/// 向导的四步，下标就是步骤条里的序号。
pub const STEPS: [&str; 4] = ["选范围", "险种与基数", "预览并写入", "完成"];

/// 对话框的宽度：预览表要一次摆下"工号、姓名、险种、旧段、截止、新段、说明"。
const DIALOG_WIDTH: Pixels = px(1080.);

/// 对话框的标题栏、底部按钮和上下边距合起来大约占这么多像素；内容区的高度从窗口高度里扣
/// （和 `support::form_dialog` 里的 `DIALOG_CHROME_HEIGHT` 是同一个约数，那个常量没有公开）。
const DIALOG_CHROME_HEIGHT: f32 = 180.;

/// 对话框的标题。
const TITLE: &str = "批量调整缴费基数";

/// 预览表的列。基准宽度合计 1046px，不超过 1080 宽的对话框里内容区的实际宽度（约 1048px），
/// 不出横向滚动条；表格更宽时多出来的宽度按基准宽度的比例分给各列。
const PREVIEW_COLUMNS: [GridColumn; 7] = [
    GridColumn::new("employee_no", "工号", 78.),
    GridColumn::new("name", "姓名", 64.),
    GridColumn::new("kind", "险种", 84.),
    GridColumn::new("old", "原来的一段", 280.),
    GridColumn::new("cut", "旧段截止", 140.),
    GridColumn::new("new", "新的一段", 170.),
    GridColumn::new("problem", "说明", 230.),
];

/// 人员多选框下拉底部的脚（[`PickManyFooter`]）：编号带 `sbw-` 前缀，不和页面上别的多选框撞。
const PEOPLE_FOOTER: PickManyFooter = PickManyFooter {
    select_all_id: "sbw-people-all",
    select_all_text: "全选筛选出的人",
    clear_id: "sbw-people-clear",
    clear_text: "清空",
};

/// 部门多选框下拉底部的脚。
const DEPARTMENT_FOOTER: PickManyFooter = PickManyFooter {
    select_all_id: "sbw-dept-all",
    select_all_text: "全选筛选出的部门",
    clear_id: "sbw-dept-clear",
    clear_text: "清空",
};

/// 险种多选框下拉底部的脚。
const KIND_FOOTER: PickManyFooter = PickManyFooter {
    select_all_id: "sbw-kind-all",
    select_all_text: "全选",
    clear_id: "sbw-kind-clear",
    clear_text: "清空",
};

/// 选范围这一步开头的说明。
const SCOPE_NOTE: &str = "先勾部门，把在册的人一次圈进来；也可以在「人员」里搜索姓名或工号，再单独增减。下面的人数就是这次要调整的范围。";

/// 预览里有问题的行时，汇总后面那一句红字。
const ERROR_NOTE: &str = "有问题的行这次不写；要把范围、月份或那几段改对之后再预览。";

/// 预览里一行问题都没有时的一句说明。
const NO_PROBLEMS: &str = "全部行都没有问题，可以写入。下面就是将要写进去的样子。";

/// 完成这一步：别的页面已经是新的数据。
const DONE_NOTE: &str =
    "缴费基数页面的列表已经是调整之后的数据；覆盖新起始月的旧段已自动截止到上一个月。";

/// 向导的四步。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Step {
    /// 选范围：部门圈人，再按姓名或工号增减。
    Scope,
    /// 选险种、填新基数、起始月份和说明。
    Fill,
    /// 预览逐人逐险种的变化，确认之后写入。
    Preview,
    /// 显示写入的结果。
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
            1 => Step::Fill,
            2 => Step::Preview,
            _ => Step::Done,
        }
    }

    /// 这一步是不是排在 `other` 的前面（步骤条只能点回走过的步骤）。
    fn is_before(self, other: Step) -> bool {
        self.index() < other.index()
    }
}

/// 批量调整缴费基数的向导（一个对话框的内容）。
pub struct BaseBatchWizard {
    /// 服务层句柄：预览、写入都经它。
    service: Arc<HrService>,
    /// 数据变更登记处：写入之后碰它一下，缴费基数页面和别的页面重新取数。
    hub: Entity<DataHub>,
    /// 跳转出口：完成之后"去操作日志看记录"经它把请求交给外壳。
    nav: Navigator,
    /// 现在停在哪一步。
    step: Step,
    /// 在册的人（带部门）；部门圈人、人员多选的选项都从它来。
    people: Vec<PersonOption>,
    /// 部门多选：勾了哪些部门。
    dept_pick: PickMany,
    /// 人员多选：这次要调整的人（最终范围）。
    people_pick: PickMany,
    /// 险种多选：这次要调整的险种。
    kind_pick: PickMany,
    /// 新基数（元/月）。
    amount: Entity<InputState>,
    /// 新一段的起始月份。
    start: Entity<MonthFieldState>,
    /// 写进每一段的说明。
    note: Entity<InputState>,
    /// 预览用的计划（不含 `expected`）；还没做过预览时是 `None`。
    plan: Option<BaseBatchPlan>,
    /// 预览的结果；回到前面改过范围或填数之后，"下一步"会重做一份。
    preview: Option<BaseBatchPreview>,
    /// 这一步的问题说明（范围没选人、写入被服务层拒绝……）：红字留在画面里，不弹窗。
    problem: Option<String>,
    /// 正在后台预览或写入：按钮先不许点。
    busy: bool,
    /// 写入的结果；有值就是做完了。
    result: Option<BaseBatchReport>,
    /// 预览的表。
    table: Entity<TableState<GridTable>>,
}

/// 画底部按钮要用的状态：对话框的构建闭包每次重画都从向导上读一遍。
#[derive(Debug, Clone, Copy)]
struct FooterState {
    step: Step,
    busy: bool,
    /// 这一步的"下一步 / 开始写入"现在能不能点。
    next_enabled: bool,
}

/// 一个输入框里的文字，去掉首尾空白。
fn text_of(state: &Entity<InputState>, cx: &App) -> String {
    state.read(cx).value().trim().to_string()
}

/// 金额的摆法（千分位、两位小数）。
fn format_cents_of(cents: i64) -> String {
    hr_domain::money::format_cents(cents)
}

/// "这次要调整 N 人"的一行（选范围这一步的脚下）。
fn scope_line(count: usize) -> String {
    if count == 0 {
        "还没有选人：勾部门圈人，或在「人员」里搜索姓名或工号挑人。".to_string()
    } else {
        format!("这次要调整 {count} 人。")
    }
}

/// 旧段怎么截止的一格：旧段截到上一个月 / 保持不动 / 原来没有登记 / 有问题时写原段在哪里。
fn old_cell(row: &BaseBatchRow) -> GridCell {
    match &row.old {
        None => GridCell::Muted("原来没有登记".to_string()),
        Some(old) => {
            let where_it_is = format!(
                "自 {} 起、{}",
                old.start_month.display(),
                format_cents_of(old.base_cents)
            );
            if row.problem.is_some() {
                GridCell::Muted(where_it_is)
            } else if let Some(cut_to) = row.cut_to {
                GridCell::text(format!("{where_it_is} 的段截止到 {}", cut_to.display()))
            } else {
                GridCell::text(format!(
                    "自 {} 起至 {} 的段（{}）保持不动",
                    old.start_month.display(),
                    old.end_month
                        .map_or_else(|| "一直有效".to_string(), |end| end.display()),
                    format_cents_of(old.base_cents)
                ))
            }
        }
    }
}

/// 新段怎么起的一格。
fn new_cell(row: &BaseBatchRow) -> GridCell {
    GridCell::text(format!(
        "自 {} 起、{}，一直有效",
        row.new_start.display(),
        format_cents_of(row.new_base_cents)
    ))
}

/// 预览表摆进表格的行。
fn preview_rows(preview: &BaseBatchPreview) -> Vec<Vec<GridCell>> {
    preview
        .rows
        .iter()
        .map(|row| {
            vec![
                GridCell::Mono(row.employee_no.clone()),
                GridCell::text(row.name.clone()),
                GridCell::text(row.kind.label().to_string()),
                old_cell(row),
                match row.cut_to {
                    Some(cut_to) => GridCell::text(format!("截止到 {}", cut_to.display())),
                    None if row.old.is_some() => GridCell::text("保持不动".to_string()),
                    None => GridCell::Empty,
                },
                new_cell(row),
                match &row.problem {
                    Some(problem) => GridCell::Problem(problem.clone()),
                    None => GridCell::Empty,
                },
            ]
        })
        .collect()
}

/// 一行红色的出错说明；`problem` 为空时什么都不画。
///
/// 当场画好、交出去的是画好的元素：`problem_line` 的返回类型放进组件库 `when_some` 的闭包里会被判成
/// 借用了闭包的参数（`AGENTS.md` 第 10 节）。
fn problem_line_block(id: &'static str, problem: Option<&str>, cx: &App) -> Option<AnyElement> {
    problem.map(|problem| widgets::problem_line(id, problem, cx).into_any_element())
}

impl BaseBatchWizard {
    /// 打开向导，返回它的实体（打开它的页面可以留着这个句柄给界面测试读状态）。
    ///
    /// `people` 是在册的人（页面已经取好），`departments` 是启用的部门名称；`bridge` 是外壳的跳转通道，
    /// 完成之后"去操作日志看记录"经它切到操作日志。
    pub fn open(
        service: Arc<HrService>,
        hub: &Entity<DataHub>,
        people: Vec<PersonOption>,
        departments: Vec<String>,
        bridge: Option<support::Bridge>,
        window: &mut Window,
        cx: &mut App,
    ) -> Entity<Self> {
        let wizard = cx.new(|cx| Self::new(service, hub, people, departments, bridge, window, cx));
        let body = wizard.clone();
        window.open_dialog(cx, move |dialog, window, cx| {
            // 内容区的高度：窗口高度减去标题、底部按钮和上下边距的约数。定高了，预览表才拿得到高度
            let height = window.bounds().size.height - px(DIALOG_CHROME_HEIGHT);
            // 写入进行中对话框不许关（Esc、点遮罩、右上角的叉都收起）：事务做到一半把向导关了，
            // 做完之后没人把结果告诉使用者
            let writing = body.read(cx).is_writing();
            dialog
                .title(TITLE)
                .w(DIALOG_WIDTH)
                .keyboard(!writing)
                .overlay_closable(!writing)
                .close_button(!writing)
                .child(
                    div()
                        .id("sbw-body")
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
        people: Vec<PersonOption>,
        departments: Vec<String>,
        bridge: Option<support::Bridge>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let table = grid::new_table(PREVIEW_COLUMNS.to_vec(), false, window, cx);
        cx.subscribe_in(&table, window, |this, _, event: &TableEvent, _, cx| {
            // 预览表只展示，不响应行点击
            let _ = (this, event, cx);
        })
        .detach();
        let dept_options: Vec<(String, String)> = departments
            .iter()
            .map(|name| (name.clone(), name.clone()))
            .collect();
        let dept_pick = PickMany::new(&dept_options, window, cx);
        let people_options: Vec<(String, String)> = people
            .iter()
            .map(|person| (person.id.0.to_string(), person.label.clone()))
            .collect();
        let people_pick = PickMany::new(&people_options, window, cx);
        let kind_options: Vec<(String, String)> = SocialKind::ALL
            .iter()
            .map(|kind| (kind.as_str().to_string(), kind.label().to_string()))
            .collect();
        let kind_pick = PickMany::new(&kind_options, window, cx);
        let amount = cx.new(|cx| {
            InputState::new(window, cx).placeholder("例如 4403.00（每个选中的险种都用这个数）")
        });
        let start_input =
            cx.new(|cx| InputState::new(window, cx).placeholder("YYYY-MM（新的一段从这个月开始）"));
        let start = cx.new(|_| MonthFieldState::wrap(start_input.clone()));
        let note =
            cx.new(|cx| InputState::new(window, cx).placeholder("写进每一段的说明，可以留空"));

        // 勾 / 取消部门：把选中的部门的在册人员并进"人员"多选（程序改选中不发事件，这里自己合并）
        cx.subscribe_in(dept_pick.entity(), window, |this, _, event, window, cx| {
            this.departments_changed(event, window, cx)
        })
        .detach();
        for state in [&amount, &note] {
            cx.subscribe_in(state, window, |this, _, event: &InputEvent, _, cx| {
                // 内容一改，上一次的问题说明就过时了
                if matches!(event, InputEvent::Change) {
                    this.clear_problem(cx);
                }
            })
            .detach();
        }
        // 从年历里选中一个月是程序填值，不发输入框的事件，但年月栏的实体会通知
        cx.observe_in(&start, window, |this, _, _, cx| this.clear_problem(cx))
            .detach();

        let mut nav = Navigator::default();
        if let Some(bridge) = bridge {
            nav.connect(bridge);
        }
        Self {
            service,
            hub: hub.clone(),
            nav,
            step: Step::Scope,
            people,
            dept_pick,
            people_pick,
            kind_pick,
            amount,
            start,
            note,
            plan: None,
            preview: None,
            problem: None,
            busy: false,
            result: None,
            table,
        }
    }

    /// 勾部门变了：把选中的部门的在册人员并进"人员"多选。已经单独挑过的人保留（只加不减；
    /// 要去掉人，在"人员"里点掉他）。程序改选中不发事件，所以这里自己把合并做完。
    fn departments_changed(
        &mut self,
        event: &ComboboxEvent<SearchableVec<String>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let ComboboxEvent::Change(selected) = event else {
            return;
        };
        if selected.is_empty() {
            return;
        }
        let mut codes: Vec<String> = self.selected_codes(cx);
        for person in &self.people {
            let code = person.id.0.to_string();
            if selected.contains(&person.department) && !codes.contains(&code) {
                codes.push(code);
            }
        }
        self.people_pick.set_values(&codes, window, cx);
        self.clear_problem(cx);
    }

    /// "人员"多选此刻选中的编码（员工编号的文字形式）。
    fn selected_codes(&self, cx: &App) -> Vec<String> {
        self.people_pick.values(cx)
    }

    /// 这次要调整的人的编号，按花名册的顺序。
    fn selected_ids(&self, cx: &App) -> Vec<EmployeeId> {
        let selected = self.selected_codes(cx);
        self.people
            .iter()
            .filter(|person| selected.contains(&person.id.0.to_string()))
            .map(|person| person.id)
            .collect()
    }

    /// 选中的险种，按险种的显示顺序。
    fn selected_kinds(&self, cx: &App) -> Vec<SocialKind> {
        // `PickMany::values` 返回的是编码（险种的存库文字），不是名称
        let selected = self.kind_pick.values(cx);
        SocialKind::ALL
            .iter()
            .filter(|kind| selected.contains(&kind.as_str().to_string()))
            .copied()
            .collect()
    }

    /// 这一步能不能往下走：选范围要选中人；填数要险种、合法的基数、起始月份都齐；
    /// 预览（这一步的"下一步"是"开始写入"）要一行问题都没有。
    pub fn can_next(&self, cx: &App) -> bool {
        if self.busy {
            return false;
        }
        match self.step {
            Step::Scope => !self.selected_codes(cx).is_empty(),
            Step::Fill => self.draft_plan(cx).is_some(),
            Step::Preview => self
                .preview
                .as_ref()
                .is_some_and(|preview| preview.error_rows == 0),
            Step::Done => false,
        }
    }

    /// 预览这一步填好了的计划；还没填好（缺人、缺险种、基数或月份不合法）时是 `None`。
    fn draft_plan(&self, cx: &App) -> Option<BaseBatchPlan> {
        // 年月栏的"选中的月份"是私有的，按它的规矩从输入框的原文解析（`YYYY-MM`）
        let start = YearMonth::parse(&text_of(self.start.read(cx).input(), cx))?;
        let amount = parse_cents(&text_of(&self.amount, cx)).ok()??;
        if amount < 0 {
            return None;
        }
        let kinds = self.selected_kinds(cx);
        if kinds.is_empty() {
            return None;
        }
        Some(BaseBatchPlan {
            employees: self.selected_ids(cx),
            kinds,
            base_cents: amount,
            start_month: start,
            note: text_of(&self.note, cx),
            expected: Vec::new(),
        })
    }

    // `next` / `back` 的窗口参数用不着，留着是为了和别的按钮同一个签名（`footer_button` 按函数指针调它们）。

    /// "下一步"：不合要求就留在原地（按钮这时候也是灰的，这里再拦一次）。
    /// 填数这一步的"下一步"就是"先预览"：直接按现在填的做一份预览。
    pub fn next(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.can_next(cx) {
            return;
        }
        match self.step {
            Step::Scope => {
                self.step = Step::Fill;
                self.problem = None;
                cx.notify();
            }
            Step::Fill => self.run_preview(window, cx),
            Step::Preview | Step::Done => {}
        }
    }

    /// "上一步"：前面的选择可能要改。
    pub fn back(&mut self, _window: &mut Window, cx: &mut Context<Self>) {
        let target = match self.step {
            Step::Fill => Step::Scope,
            Step::Preview => Step::Fill,
            _ => return,
        };
        self.jump_to(target, cx);
    }

    /// 点步骤条回到前面已经走过的步骤；后面的步骤只能按顺序走。写入已经开始或做完之后不再回去。
    pub fn jump_to(&mut self, step: Step, cx: &mut Context<Self>) {
        if self.busy || self.result.is_some() || !step.is_before(self.step) {
            return;
        }
        self.step = step;
        self.problem = None;
        cx.notify();
    }

    /// 预览（只读，不写库）：把计划交给服务层，逐人逐险种列出旧段怎么截止、新段怎么起。
    /// 在后台做，做完之前按钮不许点。
    fn run_preview(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(plan) = self.draft_plan(cx) else {
            self.problem = Some(
                "请把险种、新基数和起始月份填对：基数要填 0 或正数，月份写成 2027-04 这样的年月。"
                    .to_string(),
            );
            cx.notify();
            return;
        };
        let service = Arc::clone(&self.service);
        self.busy = true;
        self.plan = Some(plan.clone());
        self.preview = None;
        grid::show_rows(&self.table, Vec::new(), cx);
        cx.notify();
        // 后台的事做完之前向导不能被释放：对话框要是已经关了，做完之后也没人来摆结果
        let keep = cx.entity();
        cx.spawn_in(window, async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { service.preview_base_batch(&plan) })
                .await;
            let _ = this.update_in(cx, |wizard, window, cx| {
                wizard.preview_done(result, window, cx)
            });
            drop(keep);
        })
        .detach();
    }

    fn preview_done(
        &mut self,
        result: Result<BaseBatchPreview, hr_app::AppError>,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.busy = false;
        match result {
            Ok(preview) => {
                let rows = preview_rows(&preview);
                self.preview = Some(preview);
                grid::show_rows(&self.table, rows, cx);
                if self.step == Step::Fill {
                    self.step = Step::Preview;
                }
            }
            // 范围里有人不在册、金额非法这类整批的问题：留在填数这一步，原因写在画面里
            Err(error) => {
                self.step = Step::Fill;
                self.problem = Some(error.to_string());
            }
        }
        cx.notify();
    }

    /// 写入正在进行（后台在写库）。
    fn is_writing(&self) -> bool {
        self.busy && self.step == Step::Preview
    }

    /// "开始写入"：把预览的行原样放进计划交给服务层。写入前服务层会重算一遍逐行核对，
    /// 预览之后有人改过基数就整批拒——那时回到预览、按最新数据重做一份。
    pub fn write(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.busy || self.step != Step::Preview {
            return;
        }
        let Some(plan) = self.plan.clone() else {
            return;
        };
        let Some(preview) = self.preview.clone() else {
            return;
        };
        if preview.error_rows != 0 {
            return;
        }
        let plan = BaseBatchPlan {
            expected: preview.rows,
            ..plan
        };
        let service = Arc::clone(&self.service);
        self.busy = true;
        self.problem = None;
        cx.notify();
        // 写完之前向导不能被释放：做完要碰数据变更登记处、把结果告诉使用者
        let keep = cx.entity();
        cx.spawn_in(window, async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { service.batch_adjust_bases(&plan) })
                .await;
            let _ = this.update_in(cx, |wizard, window, cx| {
                wizard.write_done(result, window, cx)
            });
            drop(keep);
        })
        .detach();
    }

    fn write_done(
        &mut self,
        result: Result<BaseBatchReport, hr_app::AppError>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.busy = false;
        match result {
            Ok(report) => {
                self.result = Some(report);
                self.step = Step::Done;
                self.problem = None;
                // 缴费基数写进去了：碰一下登记处，缴费基数页面和别的页面重新取数
                self.hub.update(cx, |hub, cx| hub.touch(cx));
            }
            // 写入在一个事务里做，任何一行对不上整个不写。多半是预览之后有人改过基数：
            // 回到预览按最新数据重做一份，原因写在这一步的最上面
            Err(error) => {
                self.problem = Some(format!("批量调整没有写入，数据没有改动：{error}"));
                self.step = Step::Preview;
                self.run_preview(window, cx);
                return;
            }
        }
        cx.notify();
    }

    /// 完成之后"去操作日志看记录"：关掉向导，切到操作日志（经外壳）。
    pub fn go_audit_log(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.step != Step::Done {
            return;
        }
        window.close_dialog(cx);
        self.nav.go(Go::Page(Page::AuditLog), window, cx);
    }

    /// 取消、关闭：什么都不写（预览是只读的）。写入进行中不关。
    pub fn close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.is_writing() {
            return;
        }
        window.close_dialog(cx);
    }

    fn clear_problem(&mut self, cx: &mut Context<Self>) {
        if self.problem.is_some() {
            self.problem = None;
            cx.notify();
        }
    }

    /// 预览这一步的汇总句：共多少人、多少险种、多少行，有问题时另有红字。
    fn preview_summary(&self) -> String {
        match &self.preview {
            Some(preview) => {
                let counts = format!(
                    "共 {} 人 · {} 个险种 · {} 行，其中有问题的 {} 行",
                    preview.employees,
                    preview.kinds,
                    preview.rows.len(),
                    preview.error_rows
                );
                if preview.error_rows == 0 {
                    format!("{counts}。{NO_PROBLEMS}")
                } else {
                    format!("{counts}。{ERROR_NOTE}")
                }
            }
            None => "正在按最新数据预览……".to_string(),
        }
    }

    /// 完成这一步的第一句：写入了多少段。不写金额。
    fn done_line(&self) -> String {
        match &self.result {
            Some(report) => format!(
                "已写入 {} 段（{} 人），自 {} 起。",
                report.written,
                report.employees,
                report.start_month.display()
            ),
            None => String::new(),
        }
    }

    // --- 各步的版面 ---------------------------------------------------------------

    fn render_scope(&self, cx: &mut Context<Self>) -> AnyElement {
        let muted = cx.theme().muted_foreground;
        let count = self.selected_codes(cx).len();
        div()
            .id("sbw-scope-step")
            .test_support()
            .flex_1()
            .min_h_0()
            .v_flex()
            .gap_2()
            .pt_2()
            .child(
                div()
                    .flex_shrink_0()
                    .text_sm()
                    .text_color(muted)
                    .child(SCOPE_NOTE),
            )
            // `pick_many_field` 是表单字段，摆在单列的 `Form` 里
            .child(
                Form::new()
                    .columns(1)
                    .child(support::pick_many_field(
                        "sbw-dept",
                        "按部门圈人（在册的）",
                        &self.dept_pick,
                        false,
                        false,
                        None,
                        Some(&DEPARTMENT_FOOTER),
                    ))
                    .child(support::pick_many_field(
                        "sbw-people",
                        "人员（这次要调整的，可搜索姓名或工号）",
                        &self.people_pick,
                        true,
                        false,
                        None,
                        Some(&PEOPLE_FOOTER),
                    )),
            )
            .child(
                div()
                    .id("sbw-scope-count")
                    .test_support()
                    .flex_shrink_0()
                    .text_sm()
                    .child(scope_line(count)),
            )
            .into_any_element()
    }

    fn render_fill(&self, cx: &mut Context<Self>) -> AnyElement {
        let muted = cx.theme().muted_foreground;
        let kind_count = self.selected_kinds(cx).len();
        div()
            .id("sbw-fill-step")
            .test_support()
            .flex_1()
            .min_h_0()
            .v_flex()
            .gap_2()
            .pt_2()
            .child(div().flex_shrink_0().text_sm().text_color(muted).child(
                "给范围内每个人、每个勾选的险种各写一段同样的基数；登记的是截断上下限之前的值。",
            ))
            .child(Form::new().columns(1).child(support::pick_many_field(
                "sbw-kinds",
                "险种（可多选）",
                &self.kind_pick,
                true,
                false,
                None,
                Some(&KIND_FOOTER),
            )))
            .child(
                div()
                    .h_flex()
                    .items_end()
                    .gap_4()
                    .flex_wrap()
                    .flex_shrink_0()
                    .child(widgets::field(
                        "新基数（元/月）",
                        div().w(px(220.)).child(support::text_input(
                            &self.amount,
                            "sbw-amount",
                            false,
                            cx,
                        )),
                        cx,
                    ))
                    .child(widgets::field(
                        "起始月份",
                        div().w(px(220.)).child(support::month_control(
                            "sbw-start",
                            &self.start,
                            false,
                            cx,
                        )),
                        cx,
                    ))
                    .child(widgets::field(
                        "说明（写进每一段）",
                        div()
                            .w(px(320.))
                            .child(support::text_input(&self.note, "sbw-note", false, cx)),
                        cx,
                    )),
            )
            .child(
                div()
                    .id("sbw-kind-count")
                    .test_support()
                    .flex_shrink_0()
                    .text_xs()
                    .text_color(muted)
                    .child(if kind_count == 0 {
                        "还没有选险种。".to_string()
                    } else {
                        format!("选了 {kind_count} 个险种。")
                    }),
            )
            .into_any_element()
    }

    fn render_preview(&self, cx: &mut Context<Self>) -> AnyElement {
        let muted = cx.theme().muted_foreground;
        let problem = problem_line_block("sbw-problem", self.problem.as_deref(), cx);
        div()
            .id("sbw-preview-step")
            .test_support()
            .flex_1()
            .min_h_0()
            .v_flex()
            .gap_2()
            .pt_2()
            .child(
                div()
                    .id("sbw-preview-summary")
                    .test_support()
                    .flex_shrink_0()
                    .text_sm()
                    .child(self.preview_summary()),
            )
            .children(problem)
            // 表格直接放在这一步里（`grid::host` 自带撑满高度），外面不再套容器
            .child(grid::host(&self.table, &cx.entity()))
            .child(
                div()
                    .flex_shrink_0()
                    .text_xs()
                    .text_color(muted)
                    .child("写入之前程序会按库里的最新数据再核对一遍；预览之后有人改过基数，这次就不写，回到这里重新预览。"),
            )
            .into_any_element()
    }

    fn render_done(&self, cx: &mut Context<Self>) -> AnyElement {
        let muted = cx.theme().muted_foreground;
        let done = self.done_line();
        let log = standard_button("sbw-log")
            .label("去操作日志看记录")
            .on_click(cx.listener(|this, _, window, cx| this.go_audit_log(window, cx)));
        div()
            .id("sbw-done-step")
            .test_support()
            .flex_1()
            .min_h_0()
            .v_flex()
            .gap_2()
            .pt_2()
            .child(
                div()
                    .id("sbw-report")
                    .test_support()
                    .flex_shrink_0()
                    .text_sm()
                    .aria_label(done.clone())
                    .child(done),
            )
            .child(
                div()
                    .flex_shrink_0()
                    .text_sm()
                    .text_color(muted)
                    .child(DONE_NOTE),
            )
            // 把按钮推到这一步的右下角
            .child(div().flex_1())
            .child(div().h_flex().justify_end().child(log))
            .into_any_element()
    }

    fn render_step(&self, cx: &mut Context<Self>) -> AnyElement {
        match self.step {
            Step::Scope => self.render_scope(cx),
            Step::Fill => self.render_fill(cx),
            Step::Preview => self.render_preview(cx),
            Step::Done => self.render_done(cx),
        }
    }

    fn footer_state(&self, cx: &App) -> FooterState {
        FooterState {
            step: self.step,
            busy: self.busy,
            next_enabled: self.can_next(cx),
        }
    }

    // --- 界面测试读、填 -----------------------------------------------------------

    /// 现在停在哪一步。
    pub fn step(&self) -> Step {
        self.step
    }

    /// 此刻的预览；还没做过预览时是 `None`。
    pub fn preview(&self) -> Option<&BaseBatchPreview> {
        self.preview.as_ref()
    }

    /// 写入的结果；没写完时是 `None`。
    pub fn report(&self) -> Option<&BaseBatchReport> {
        self.result.as_ref()
    }

    /// 此刻的问题说明。
    pub fn problem(&self) -> Option<&str> {
        self.problem.as_deref()
    }

    /// 是否正在后台预览或写入。
    pub fn busy(&self) -> bool {
        self.busy
    }

    /// 此刻选中的人数（选范围这一步的脚下那一句的数）。
    pub fn scope_count(&self, cx: &App) -> usize {
        self.selected_codes(cx).len()
    }

    /// 设这次要调整的人（界面测试用）。程序改选中不发事件，所以这里替界面清掉上一次的提示
    /// （界面上是人点出来的，事件会清）。
    pub fn select_people(
        &mut self,
        ids: &[EmployeeId],
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let codes: Vec<String> = ids.iter().map(|id| id.0.to_string()).collect();
        self.people_pick.set_values(&codes, window, cx);
        self.clear_problem(cx);
    }

    /// 设这次要调整的险种（界面测试用，按存库的文字选）。
    pub fn select_kinds(
        &mut self,
        kinds: &[SocialKind],
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let codes: Vec<String> = kinds.iter().map(|kind| kind.as_str().to_string()).collect();
        self.kind_pick.set_values(&codes, window, cx);
        self.clear_problem(cx);
    }

    /// 往填数这一步里填一项（界面测试用）：`field` 是 `amount`（新基数）、`start`（起始月份）、
    /// `note`（说明）。程序填值不发事件，所以这里替界面清掉上一次的提示。
    pub fn fill(
        &mut self,
        field: &'static str,
        value: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match field {
            "amount" => self.amount.update(cx, |input, cx| {
                input.set_value(value.to_string(), window, cx)
            }),
            "note" => self.note.update(cx, |input, cx| {
                input.set_value(value.to_string(), window, cx)
            }),
            "start" => {
                let input = self.start.read(cx).input().clone();
                input.update(cx, |input, cx| {
                    input.set_value(value.to_string(), window, cx)
                });
            }
            _ => {}
        }
        self.clear_problem(cx);
        cx.notify();
    }
}

impl Render for BaseBatchWizard {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let me = cx.entity().downgrade();
        // 步骤条可以点回走过的步骤；后台做事时、做完之后不再让人回去
        let stepper = Stepper::new("sbw-steps")
            .selected_index(self.step.index())
            .items(STEPS.iter().map(|title| StepperItem::new().child(*title)))
            .disabled(self.busy || self.result.is_some())
            .on_click(move |step, _, cx| {
                let _ = me.update(cx, |wizard, cx| wizard.jump_to(Step::from_index(*step), cx));
            });
        div()
            .id("sbw-wizard")
            .test_support()
            .size_full()
            .v_flex()
            .gap_3()
            .p_4()
            .child(div().flex_shrink_0().child(stepper))
            .child(self.render_step(cx))
    }
}

/// 底部的一个按钮：点了回到向导的 `action` 上。`primary` 是主操作（实心的那一种）；`enabled` 为假时是灰的；
/// `loading` 为真时按钮里画一个进度圈。
fn footer_button(
    id: &'static str,
    label: &'static str,
    primary: bool,
    enabled: bool,
    loading: bool,
    wizard: &Entity<BaseBatchWizard>,
    action: fn(&mut BaseBatchWizard, &mut Window, &mut Context<BaseBatchWizard>),
) -> AnyElement {
    let wizard = wizard.clone();
    let button = standard_button(id).label(label);
    let button = if primary { button.primary() } else { button };
    button
        .disabled(!enabled)
        // 后台做的时候按钮里画一个进度圈（组件库的 loading：样子不变、但点了没有反应）
        .loading(loading)
        .on_click(move |_, window, cx| {
            wizard.update(cx, |wizard, cx| action(wizard, window, cx));
        })
        .into_any_element()
}

/// 对话框底部的一行按钮：每一步不一样。预览进行中"开始写入"是灰的；写入在后台做完才许再动。
fn footer(wizard: &Entity<BaseBatchWizard>, cx: &App) -> DialogFooter {
    let state = wizard.read(cx).footer_state(cx);
    let mut footer = DialogFooter::new();
    match state.step {
        Step::Scope => footer.extend([
            footer_button(
                "sbw-cancel",
                "取消",
                false,
                true,
                false,
                wizard,
                BaseBatchWizard::close,
            ),
            footer_button(
                "sbw-next",
                "下一步",
                true,
                state.next_enabled,
                false,
                wizard,
                BaseBatchWizard::next,
            ),
        ]),
        Step::Fill => footer.extend([
            footer_button(
                "sbw-prev",
                "上一步",
                false,
                !state.busy,
                false,
                wizard,
                BaseBatchWizard::back,
            ),
            footer_button(
                "sbw-next",
                "下一步（先预览）",
                true,
                state.next_enabled,
                state.busy,
                wizard,
                BaseBatchWizard::next,
            ),
        ]),
        Step::Preview => footer.extend([
            footer_button(
                "sbw-prev",
                "上一步",
                false,
                !state.busy,
                false,
                wizard,
                BaseBatchWizard::back,
            ),
            footer_button(
                "sbw-write",
                "开始写入",
                true,
                state.next_enabled && !state.busy,
                state.busy,
                wizard,
                BaseBatchWizard::write,
            ),
        ]),
        Step::Done => footer.extend([footer_button(
            "sbw-close",
            "关闭",
            false,
            true,
            false,
            wizard,
            BaseBatchWizard::close,
        )]),
    }
    footer
}
