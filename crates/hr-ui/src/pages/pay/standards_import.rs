//! 薪酬标准批量导入向导：四步——选文件、预览、确认写入、完成（界面分册 2.5）。
//!
//! 入口是薪酬标准页面右上角的"批量导入…"（按钮编号 `std-import`，在 [`super::standards`] 里，界面分册 2.5）：那个按钮
//! 的处理函数调用 [`StandardsImportWizard::open`]，把服务层句柄、数据变更登记处和外壳的跳转通道（那一页
//! `connect_shell` 收到的通道）交给向导；通道没登记时那一页不打开向导、弹一句说明。
//! 接线的那几行在 `standards.rs` 里——总纲 4.2 把那个文件归 WP27 独占，可它原来的注释把接线留给了 WP28
//! （归属缺口，经主会话授权由本包补上）。
//! 读文件、把每一行对着库分类、先自动备份再写入都在服务层（`hr_app::pay::standards_import`）；这里只负责
//! 收集文件、把每一步的结果摆出来，让使用者在写入之前看清"将新增几条、修改几条"，并写明写入之前程序会先自动备份；
//! 确认和完成这两步各带一句已封账月份的提醒（总纲 5.2：显示提示、不拦）。
//!
//! 带表格的对话框自己拼，不用 [`crate::support::form_dialog`]：它的内容区是限高滚动的，表格在里面拿不到高度
//! （`AGENTS.md` 第 10 节）。内容区另起编号 `std-import-body`、高度取"窗口高度 − 180px"，里面是步骤条和
//! 这一步的内容；底部按钮的编号也都各起各的（不用 `form_dialog` 的 `dialog-cancel`）。向导的根节点、
//! 内容区和各按钮的编号都带 `std-import-` 前缀；只有页面按钮本身叫 `std-import`，这里不再用这个名字。
//!
//! 预览里只有计数和问题清单（服务层的 `SimpleImportPreview` 就这些，没有逐行的数据），所以预览表只列有问题的行：
//! 这一步能看到的只有有问题的行；没问题的行要核对内容，回头核对文件。

use std::path::PathBuf;
use std::sync::Arc;

use gpui_kit::assets::IconName;
use gpui_kit::component::button::ButtonVariants as _;
use gpui_kit::component::dialog::DialogFooter;
use gpui_kit::component::spinner::Spinner;
use gpui_kit::component::stepper::{Stepper, StepperItem};
use gpui_kit::component::table::{TableEvent, TableState};
use gpui_kit::component::{ActiveTheme, Disableable, Sizable, StyledExt, WindowExt};
use gpui_kit::{
    AnyElement, App, AppContext, Context, Entity, InteractiveElement, IntoElement, ParentElement,
    Pixels, Render, StatefulInteractiveElement as _, Styled, TestSupportExt, Window, div, px,
};

use hr_app::AppError;
use hr_app::HrService;
use hr_app::pay::view::{SimpleImportPreview, SimpleImportResult};

use crate::grid::{self, GridCell, GridColumn, GridTable};
use crate::metrics::standard_button;
use crate::nav::Page;
use crate::support::{self, Bridge, DataHub, Go, Navigator};
use crate::table_fit;
use crate::widgets;

/// 向导的四步，下标就是步骤条里的序号。
pub const STEPS: [&str; 4] = ["选文件", "预览", "确认写入", "完成"];

/// 对话框的宽度（界面分册 2.5）。
const DIALOG_WIDTH: Pixels = px(920.);

/// 对话框的标题栏、底部按钮和上下边距合起来大约占这么多像素；内容区的高度从窗口高度里扣
/// （和 `support::form_dialog` 里的 `DIALOG_CHROME_HEIGHT` 是同一个约数，那个常量没有公开）。
const DIALOG_CHROME_HEIGHT: f32 = 180.;

/// 对话框的标题。
const TITLE: &str = "批量导入薪酬标准";

/// 第一步对文件格式的说明：格式按服务层的读法（第一张工作表、表头在第 1 行、按表头文字找列），
/// 最后一句和一期导入向导的说明一个口径。
///
/// 表头的文字单独列成一句、括号不紧跟在列表后面、填法另起一句：原来写成"发法（年薪制 / 固定月金额）"，
/// 照着做表的人会把括号连同里面的字一起写进表头，导入时报"缺了发法、生效月份"（2026-12-25 用编造的文件试出来的）。
const FILE_NOTE: &str = "Excel 的第一张工作表，表头在第 1 行，一共六列，文字分别是：工号、姓名、发法、金额（元）、生效月份、备注。列的顺序不限。发法填「年薪制」或「固定月金额」，生效月份写成 2027-01 这样的形式，备注可以不填。只在本机读取、不外传。";

/// 预览里有问题的行时，汇总下面那一句红字。
const ERROR_NOTE: &str = "有问题的行要先在文件里改掉，这次不会写入。";

/// 预览里一行问题都没有时的说明。
const NO_PROBLEMS: &str = "没有发现问题的行。";

/// 确认这一步关于备份和日志的说明。
const BACKUP_NOTE: &str = "写入之前程序会先自动备份；导入结果记进操作日志。";

/// 确认这一步：有新增时多的一句（衔接的规矩和服务层一样，`hr_app::pay::standards_import` 的模块说明）。
const INSERT_NOTE: &str =
    "新增的一段接在这个人原来最后一段的后面时，原来的一段自动截止到新一段生效月份的上一个月。";

/// 确认这一步：有修改时多的一句（修改覆盖的是哪几样，回头的路是那份备份）。
const UPDATE_NOTE: &str =
    "修改是覆盖那一段的发法、金额和备注；要回到导入前的样子，用写入前自动做的那份备份恢复。";

/// 确认、完成这两步：这次有东西要写进薪酬标准时多的一句（总纲 5.2：日期段落在已封账月份时显示提示、不拦）。
///
/// 预览分不出哪几行落在已封账月份——服务层只给计数和问题清单，追溯提示导入不返回（`hr_app::pay::standards_import`
/// 的写入一段），所以这一句固定给、不去数行；全跳过的文件什么都不改，不用提。第一句就是服务层手工保存后给的
/// 那句（`hr_app::pay::standards::TRACEBACK_HINT`，单元测试盯着两处一致），后半句是封账的规矩（总纲 1.4 第 14 条：
/// 更正只在之后的月份补发或补扣）。差额是多少系统不替人算（存储与服务分册第八节第 15 条还没定）。
///
/// 公开是为了界面测试能对着它断言；画面上它由 [`StandardsImportWizard::closed_month_note`] 给出。
pub const CLOSED_MONTH_NOTE: &str = "导入的日期段落在已封账月份里时，已封账月份的工资不变。按新标准重算那几个月和已发之间的差额，请在之后的月份做补发或补扣。";

/// 完成这一步：备份在哪里、怎么回去。
const BACKUP_DONE_NOTE: &str =
    "导入前的数据备份：{}。想回到导入前的样子，到「备份与恢复」用它恢复。";

/// 完成这一步：别的页面已经是新的数据。
const DONE_NOTE: &str = "薪酬标准页面的列表已经是导入之后的数据。";

/// 问题表的列：Excel 行号、说明（文字来自服务层）。
const PROBLEM_COLUMNS: [GridColumn; 2] = [
    GridColumn::right("row", "Excel 行号", 96.),
    GridColumn::new("problem", "说明", 640.),
];

/// 向导的四步。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Step {
    /// 选文件。
    Pick,
    /// 预览：计数和有问题的行。
    Preview,
    /// 确认写入：写明将新增、修改几条，先自动备份。
    Confirm,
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
            0 => Step::Pick,
            1 => Step::Preview,
            2 => Step::Confirm,
            _ => Step::Done,
        }
    }

    /// 这一步是不是排在 `other` 的前面。
    fn is_before(self, other: Step) -> bool {
        self.index() < other.index()
    }
}

/// 薪酬标准批量导入向导（一个对话框的内容）。
pub struct StandardsImportWizard {
    /// 服务层句柄：预览、写入都经它。
    service: Arc<HrService>,
    /// 数据变更登记处：写入之后碰它一下，薪酬标准页面和别的页面重新取数。
    hub: Entity<DataHub>,
    /// 跳转出口：完成之后"去操作日志看记录"经它把请求交给外壳。
    nav: Navigator,
    /// 现在停在哪一步。
    step: Step,
    /// 选定的文件。
    path: Option<PathBuf>,
    /// 这个文件对着库核对的结果；换了文件、还在核对时是 `None`。
    preview: Option<SimpleImportPreview>,
    /// 这一步的问题说明（文件读不出来、写入被服务层拒绝……）：红字留在画面里，不弹窗。
    problem: Option<String>,
    /// 正在后台读文件核对或写入：按钮先不许点。
    busy: bool,
    /// 核对完要不要直接回到预览这一步（从预览或后面几步换了文件时）。
    resume: bool,
    /// 写入的结果；有值就是做完了。
    result: Option<SimpleImportResult>,
    /// 预览的问题表。
    table: Entity<TableState<GridTable>>,
}

/// 画底部按钮要用的状态：对话框的构建闭包每次重画都从向导上读一遍。
#[derive(Debug, Clone, Copy)]
struct FooterState {
    step: Step,
    busy: bool,
    /// 这一步的"下一步"现在能不能点。
    next_enabled: bool,
}

/// 汇总里的一段："新增 N 条 · 修改 N 条 · 跳过 N 条（和已有的一样）"。
fn counts_line(preview: &SimpleImportPreview) -> String {
    format!(
        "新增 {} 条 · 修改 {} 条 · 跳过 {} 条（和已有的一样）",
        preview.to_insert, preview.to_update, preview.to_skip
    )
}

/// 汇总行：先写文件名和工作表名，再写四种计数。
fn summary_line(preview: &SimpleImportPreview) -> String {
    format!(
        "文件 {} · 工作表「{}」：{} · 有问题 {} 条",
        preview.file_name,
        preview.sheet,
        counts_line(preview),
        preview.problems.len()
    )
}

/// 确认这一步的第一句：将新增、修改、跳过多少。不写金额。
fn confirm_line(preview: &SimpleImportPreview) -> String {
    format!(
        "将新增 {} 条、修改 {} 条，跳过 {} 条。",
        preview.to_insert, preview.to_update, preview.to_skip
    )
}

/// 完成这一步的第一句：已导入多少。不写金额。
fn done_line(result: &SimpleImportResult) -> String {
    format!(
        "已导入：新增 {} 条、修改 {} 条、跳过 {} 条。",
        result.inserted, result.updated, result.skipped
    )
}

/// 一行红色的出错说明；`problem` 为空时什么都不画。
///
/// 当场画好、交出去的是画好的元素：`problem_line` 的返回类型放进组件库 `when_some` 的闭包里会被判成借用了
/// 闭包的参数（`AGENTS.md` 第 10 节）。
fn problem_line_block(id: &'static str, problem: Option<&str>, cx: &App) -> Option<AnyElement> {
    problem.map(|problem| widgets::problem_line(id, problem, cx).into_any_element())
}

/// 一行橙色的提醒（已封账月份的那一句）；`hint` 为空时什么都不画。道理同 [`problem_line_block`]。
fn hint_line_block(id: &'static str, hint: Option<&'static str>, cx: &App) -> Option<AnyElement> {
    hint.map(|hint| widgets::hint_line(id, hint, cx).into_any_element())
}

/// 这次会不会改到薪酬标准（有新增或有修改）：改到了才提醒已封账月份的事，只是提醒、不拦。
fn writes_anything(inserted: usize, updated: usize) -> bool {
    inserted + updated > 0
}

/// 底部的一个按钮：点了回到向导的 `action` 上。`primary` 是主操作（实心的那一种）；`enabled` 为假时是灰的；
/// `loading` 为真时按钮里画一个进度圈。
fn footer_button(
    id: &'static str,
    label: &'static str,
    primary: bool,
    enabled: bool,
    loading: bool,
    wizard: &Entity<StandardsImportWizard>,
    action: fn(&mut StandardsImportWizard, &mut Window, &mut Context<StandardsImportWizard>),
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

/// 对话框底部的一行按钮：每一步不一样（界面分册 2.5）。写入进行中"上一步""开始写入"都是灰的，写入在后台
/// 做完才许再动；读文件核对的时候还能取消（读文件不写库）。
fn footer(wizard: &Entity<StandardsImportWizard>, cx: &App) -> DialogFooter {
    let state = wizard.read(cx).footer_state();
    let mut footer = DialogFooter::new();
    match state.step {
        Step::Pick => footer.extend([
            footer_button(
                "std-import-cancel",
                "取消",
                false,
                true,
                false,
                wizard,
                StandardsImportWizard::close,
            ),
            footer_button(
                "std-import-next",
                "下一步",
                true,
                state.next_enabled,
                false,
                wizard,
                StandardsImportWizard::next,
            ),
        ]),
        Step::Preview => footer.extend([
            footer_button(
                "std-import-prev",
                "上一步",
                false,
                !state.busy,
                false,
                wizard,
                StandardsImportWizard::back,
            ),
            footer_button(
                "std-import-repick",
                "换一个文件…",
                false,
                !state.busy,
                false,
                wizard,
                StandardsImportWizard::pick_file,
            ),
            footer_button(
                "std-import-next",
                "下一步",
                true,
                state.next_enabled,
                false,
                wizard,
                StandardsImportWizard::next,
            ),
        ]),
        Step::Confirm => footer.extend([
            footer_button(
                "std-import-prev",
                "上一步",
                false,
                !state.busy,
                false,
                wizard,
                StandardsImportWizard::back,
            ),
            footer_button(
                "std-import-confirm",
                "开始写入",
                true,
                !state.busy,
                state.busy,
                wizard,
                StandardsImportWizard::confirm,
            ),
        ]),
        Step::Done => footer.extend([footer_button(
            "dialog-close",
            "关闭",
            false,
            true,
            false,
            wizard,
            StandardsImportWizard::close,
        )]),
    }
    footer
}

impl StandardsImportWizard {
    /// 打开向导，返回它的实体（打开它的页面可以留着这个句柄给界面测试读状态）。
    ///
    /// `bridge` 是外壳的跳转通道：完成之后"去操作日志看记录"经它切到操作日志；没有登记时那一步什么都不发生
    /// （[`Navigator::go`]）。对话框归窗口管，关掉时这道层就撤了。
    ///
    /// 调用它的是薪酬标准页面"批量导入…"的处理函数（`standards.rs` 的 `open_import`，见模块说明的开头）。
    pub fn open(
        service: Arc<HrService>,
        hub: &Entity<DataHub>,
        bridge: Option<Bridge>,
        window: &mut Window,
        cx: &mut App,
    ) -> Entity<Self> {
        let wizard = cx.new(|cx| Self::new(service, hub, bridge, window, cx));
        let body = wizard.clone();
        window.open_dialog(cx, move |dialog, window, cx| {
            // 内容区的高度：窗口高度减去标题、底部按钮和上下边距的约数。定高了，预览的问题表才拿得到高度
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
                        .id("std-import-body")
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
        bridge: Option<Bridge>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let table = grid::new_table(PROBLEM_COLUMNS.to_vec(), true, window, cx);
        cx.subscribe_in(&table, window, |this, _, event: &TableEvent, _, cx| {
            this.on_table_event(event, cx)
        })
        .detach();
        let mut nav = Navigator::default();
        if let Some(bridge) = bridge {
            nav.connect(bridge);
        }
        Self {
            service,
            hub: hub.clone(),
            nav,
            step: Step::Pick,
            path: None,
            preview: None,
            problem: None,
            busy: false,
            resume: false,
            result: None,
            table,
        }
    }

    // --- 选文件、核对 -----------------------------------------------------------

    /// "选择文件…"：系统弹出选择文件的对话框，选好之后读文件、对着库核对（都在后台）。
    /// 取消选择、或者打不开选择框时什么都不做。
    pub fn pick_file(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        let receiver = cx.prompt_for_paths(support::pick_files(false));
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(Some(mut paths))) = receiver.await else {
                return;
            };
            let Some(path) = paths.pop() else {
                return;
            };
            let _ = this.update_in(cx, |wizard, window, cx| wizard.use_file(path, window, cx));
        })
        .detach();
    }

    /// 读指定的文件并核对（界面测试用，不弹选择框；选到文件之后也走这里）。
    /// 读文件和分类在后台线程做，做完之前按钮不许点。原来停在预览或后面几步时（"换一个文件…"），
    /// 核对完直接回到预览。
    pub fn use_file(&mut self, path: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        let resume = self.step != Step::Pick;
        self.path = Some(path.clone());
        self.problem = None;
        self.preview_file(path, resume, window, cx);
    }

    /// 在后台读文件、对着库分类（服务层的预览，不写库）。原来那一份预览先收起：文件换了，它不算数了。
    fn preview_file(
        &mut self,
        path: PathBuf,
        resume: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let service = Arc::clone(&self.service);
        self.busy = true;
        self.resume = resume;
        self.preview = None;
        grid::show_rows(&self.table, Vec::new(), cx);
        cx.notify();
        // 后台的事做完之前向导不能被释放：对话框要是已经关了，做完之后也没人来摆结果
        let keep = cx.entity();
        cx.spawn_in(window, async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { service.preview_standards_import(&path) })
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
        result: Result<SimpleImportPreview, AppError>,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.busy = false;
        let resume = std::mem::take(&mut self.resume);
        match result {
            Ok(preview) => {
                self.preview = Some(preview);
                self.show_problems(cx);
                if resume {
                    self.step = Step::Preview;
                }
            }
            // 文件读不出来（不是 Excel、第一行缺表头……）：回到选文件这一步，原因写在画面里，换一个文件再试
            Err(error) => {
                self.step = Step::Pick;
                self.problem = Some(format!("文件读不出来：{error}"));
            }
        }
        cx.notify();
    }

    /// 把预览里有问题的行摆进表里：Excel 行号、说明（红字）。
    fn show_problems(&self, cx: &mut Context<Self>) {
        let rows: Vec<Vec<GridCell>> = self
            .preview
            .iter()
            .flat_map(|preview| preview.problems.iter())
            .map(|(row_no, text)| vec![GridCell::number(row_no), GridCell::Problem(text.clone())])
            .collect();
        grid::show_rows(&self.table, rows, cx);
    }

    // --- 前后翻步 ---------------------------------------------------------------

    /// 这一步能不能往下走：选了文件并且核对过；预览里一行问题都没有。
    pub fn can_next(&self) -> bool {
        if self.busy {
            return false;
        }
        match self.step {
            Step::Pick => self.preview.is_some(),
            Step::Preview => self
                .preview
                .as_ref()
                .is_some_and(|preview| !preview.has_errors),
            Step::Confirm | Step::Done => false,
        }
    }

    // `next` / `back` 用不着窗口，参数留着是为了和别的按钮同一个签名（`footer_button` 按函数指针调它们）。

    /// "下一步"：不合要求就留在原地（按钮这时候也是灰的，这里再拦一次）。
    pub fn next(&mut self, _window: &mut Window, cx: &mut Context<Self>) {
        if !self.can_next() {
            return;
        }
        let target = match self.step {
            Step::Pick => Step::Preview,
            Step::Preview => Step::Confirm,
            Step::Confirm | Step::Done => return,
        };
        self.step = target;
        self.problem = None;
        cx.notify();
    }

    /// "上一步"：前面的选择可能要改。
    pub fn back(&mut self, _window: &mut Window, cx: &mut Context<Self>) {
        let target = match self.step {
            Step::Preview => Step::Pick,
            Step::Confirm => Step::Preview,
            Step::Pick | Step::Done => return,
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

    // --- 写入 -------------------------------------------------------------------

    /// 写入正在进行（后台在写库）。
    fn is_writing(&self) -> bool {
        self.busy && self.step == Step::Confirm
    }

    /// "开始写入"：交给服务层，它先自动备份再写，任何一行出问题整批撤销。
    /// 第三步本身就是确认——将新增、修改几条和"先自动备份"都在那一步里写着，这里不再弹第二个确认框。
    pub fn confirm(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.busy || !self.can_confirm() {
            return;
        }
        let Some(path) = self.path.clone() else {
            return;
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
                .spawn(async move { service.apply_standards_import(&path) })
                .await;
            let _ = this.update_in(cx, |wizard, window, cx| {
                wizard.apply_done(result, window, cx)
            });
            drop(keep);
        })
        .detach();
    }

    /// 停在确认这一步、预览里没有问题、选着文件：这才写得进去（服务层写入前还会再校验一遍）。
    fn can_confirm(&self) -> bool {
        self.step == Step::Confirm
            && self.path.is_some()
            && self
                .preview
                .as_ref()
                .is_some_and(|preview| !preview.has_errors)
    }

    fn apply_done(
        &mut self,
        result: Result<SimpleImportResult, AppError>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.busy = false;
        match result {
            Ok(result) => {
                // 通知里写导入了多少条，不写金额（同一期日志的规矩）
                let text = done_line(&result);
                self.result = Some(result);
                self.step = Step::Done;
                // 薪酬标准写进去了：碰一下登记处，薪酬标准页面和别的页面重新取数
                self.hub.update(cx, |hub, cx| hub.touch(cx));
                support::success(text, window, cx);
            }
            // 写入在一个事务里做，任何一行失败整个撤销，不会只写进去一半。多半是文件在预览之后又改过：
            // 回到预览重新核对一遍，这一回的问题行摆出来，原因写在这一步的最上面
            Err(error) => {
                self.problem = Some(format!("导入没有完成，数据没有改动：{error}"));
                self.step = Step::Preview;
                if let Some(path) = self.path.clone() {
                    self.preview_file(path, false, window, cx);
                }
            }
        }
        cx.notify();
    }

    // --- 完成、关掉 -------------------------------------------------------------

    /// 完成之后"去操作日志看记录"：关掉向导，切到操作日志（经外壳）。
    pub fn go_audit_log(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.step != Step::Done {
            return;
        }
        window.close_dialog(cx);
        self.nav.go(Go::Page(Page::AuditLog), window, cx);
    }

    /// 取消、关闭：什么都不写。写入进行中不关。
    pub fn close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.is_writing() {
            return;
        }
        window.close_dialog(cx);
    }

    fn on_table_event(&mut self, event: &TableEvent, cx: &mut Context<Self>) {
        // 使用者拖完了列边界：记住新的宽度，之后窗口变宽变窄都按它来分配
        if let TableEvent::ColumnWidthsChanged(widths) = event {
            table_fit::after_column_resize(&self.table, widths, cx);
        }
    }

    // --- 界面测试读状态 ---------------------------------------------------------

    /// 现在停在哪一步。
    pub fn step(&self) -> Step {
        self.step
    }

    /// 正在后台读文件核对或写入。
    pub fn busy(&self) -> bool {
        self.busy
    }

    /// 选定的文件不带路径的文件名；没选时是空串。
    pub fn file_name(&self) -> String {
        self.path
            .as_ref()
            .and_then(|path| path.file_name())
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_default()
    }

    /// 这个文件核对的结果；没选文件、还在核对、读不出来时是 `None`。
    pub fn preview(&self) -> Option<&SimpleImportPreview> {
        self.preview.as_ref()
    }

    /// 写入的结果；没做完时是 `None`。
    pub fn result(&self) -> Option<&SimpleImportResult> {
        self.result.as_ref()
    }

    /// 此刻的问题说明。
    pub fn problem(&self) -> Option<&str> {
        self.problem.as_deref()
    }

    /// 预览这一步的汇总行：先写文件名和工作表名，再写四种计数。
    pub fn summary_text(&self) -> String {
        self.preview.as_ref().map(summary_line).unwrap_or_default()
    }

    /// 确认这一步的第一句：将新增、修改、跳过多少。
    pub fn confirm_text(&self) -> String {
        self.preview.as_ref().map(confirm_line).unwrap_or_default()
    }

    /// 确认这一步在备份说明下面多出来的几句：有新增、有修改时各一句，说清各自改动什么。
    pub fn impact_notes(&self) -> Vec<&'static str> {
        let Some(preview) = &self.preview else {
            return Vec::new();
        };
        let mut notes = Vec::new();
        if preview.to_insert > 0 {
            notes.push(INSERT_NOTE);
        }
        if preview.to_update > 0 {
            notes.push(UPDATE_NOTE);
        }
        notes
    }

    /// 确认这一步关于已封账月份的提醒（[`CLOSED_MONTH_NOTE`]）：这次有东西要写才有；全跳过时是 `None`。
    /// 只提醒、不拦——"开始写入"照常能点（总纲 5.2）。
    pub fn closed_month_note(&self) -> Option<&'static str> {
        let preview = self.preview.as_ref()?;
        writes_anything(preview.to_insert, preview.to_update).then_some(CLOSED_MONTH_NOTE)
    }

    /// 完成这一步关于已封账月份的提醒：这次真的写进去了东西才有。
    pub fn done_closed_month_note(&self) -> Option<&'static str> {
        let result = self.result.as_ref()?;
        writes_anything(result.inserted, result.updated).then_some(CLOSED_MONTH_NOTE)
    }

    /// 完成这一步的说明：备份在哪里、怎么回去。没做完时是空串。
    pub fn backup_text(&self) -> String {
        self.result
            .as_ref()
            .map(|result| {
                let name = result
                    .backup
                    .file_name()
                    .map(|name| name.to_string_lossy().into_owned())
                    .unwrap_or_else(|| result.backup.display().to_string());
                BACKUP_DONE_NOTE.replace("{}", &name)
            })
            .unwrap_or_default()
    }

    /// 预览的问题表。
    pub fn table(&self) -> &Entity<TableState<GridTable>> {
        &self.table
    }

    fn footer_state(&self) -> FooterState {
        FooterState {
            step: self.step,
            busy: self.busy,
            next_enabled: self.can_next(),
        }
    }

    // --- 画面 -------------------------------------------------------------------

    /// 这一步在后台做事时的那一行：进度圈加一句说明。
    fn render_busy(&self, cx: &App) -> Option<AnyElement> {
        if !self.busy {
            return None;
        }
        let text = if self.step == Step::Confirm {
            "正在写入，请稍候…"
        } else {
            "正在读取文件并核对，请稍候…"
        };
        Some(
            div()
                .id("std-import-busy")
                .test_support()
                .flex_shrink_0()
                .h_flex()
                .items_center()
                .gap_2()
                .text_sm()
                .text_color(cx.theme().muted_foreground)
                .child(Spinner::new().small())
                .child(text.to_string())
                .into_any_element(),
        )
    }

    /// 第一步：居中的选文件区。
    fn render_pick(&self, cx: &mut Context<Self>) -> AnyElement {
        // 选了文件之后标题换成文件名：看得见选的是哪一个
        let title = if self.path.is_some() {
            format!("已选择：{}", self.file_name())
        } else {
            "选择要导入的薪酬标准表".to_string()
        };
        let pick = standard_button("std-import-pick")
            .primary()
            .label("选择文件…")
            .disabled(self.busy)
            .on_click(cx.listener(|this, _, window, cx| this.pick_file(window, cx)));
        div()
            .id("std-import-pick-step")
            .test_support()
            .flex_1()
            .min_h_0()
            .v_flex()
            .gap_2()
            .children(self.render_busy(cx))
            .children(problem_line_block(
                "std-import-problem",
                self.problem.as_deref(),
                cx,
            ))
            .child(
                div()
                    .id("std-import-pick-area")
                    .test_support()
                    .flex_1()
                    .min_h_0()
                    .child(widgets::empty_state(
                        IconName::FileSpreadsheet,
                        title,
                        FILE_NOTE,
                        Some(pick.into_any_element()),
                    )),
            )
            .into_any_element()
    }

    /// 第二步：汇总行、有问题时的一句红字、问题表（只列有问题的行；一行都没有时写一句说明、没有表格）。
    fn render_preview(&self, cx: &mut Context<Self>) -> AnyElement {
        let me = cx.entity();
        let muted = cx.theme().muted_foreground;
        let mut body = div()
            .id("std-import-preview-step")
            .test_support()
            .flex_1()
            .min_h_0()
            .v_flex()
            .gap_2()
            .children(problem_line_block(
                "std-import-problem",
                self.problem.as_deref(),
                cx,
            ))
            // 写入被拒之后回到这一步重新核对：核对期间表格收起，这一行说明在做什么
            .children(self.render_busy(cx));
        if let Some(preview) = &self.preview {
            let problems = preview.problems.len();
            // "有问题"那一段有问题时是红的，没有问题时和前面的字一个颜色
            let problem_color = if problems > 0 {
                cx.theme().danger
            } else {
                cx.theme().foreground
            };
            body = body
                .child(
                    div()
                        .id("std-import-summary")
                        .test_support()
                        .flex_shrink_0()
                        .h_flex()
                        .flex_wrap()
                        .text_sm()
                        .aria_label(summary_line(preview))
                        .child(div().min_w_0().text_color(muted).child(format!(
                            "文件 {} · 工作表「{}」：",
                            preview.file_name, preview.sheet
                        )))
                        .child(div().min_w_0().child(counts_line(preview)))
                        .child(
                            div()
                                .min_w_0()
                                .text_color(problem_color)
                                .child(format!(" · 有问题 {problems} 条")),
                        ),
                )
                .children(problem_line_block(
                    "std-import-error-note",
                    preview.has_errors.then_some(ERROR_NOTE),
                    cx,
                ));
        }
        // 重新核对的时候表格先收起，上面那一行"正在读取文件并核对…"说明在做什么
        let content: Option<AnyElement> = if self.busy {
            None
        } else if let Some(preview) = &self.preview {
            if preview.problems.is_empty() {
                Some(
                    div()
                        .id("std-import-clean")
                        .test_support()
                        .flex_shrink_0()
                        .text_sm()
                        .text_color(muted)
                        .child(NO_PROBLEMS)
                        .into_any_element(),
                )
            } else {
                // 表格拿剩下的高度。外面是两层登记过编号、都铺满的容器：外层 `std-import-table` 占剩下的高度，
                // 内层 `std-import-problems` 是问题表本身的名字（界面分册 2.5）。`table_fit::host` 自己的容器
                // 只有编号、没有登记，测试找不到它，所以要有这两层；除此之外不再套容器，表格才有高度
                Some(
                    div()
                        .id("std-import-table")
                        .test_support()
                        .flex_1()
                        .min_h_0()
                        .child(
                            div()
                                .id("std-import-problems")
                                .test_support()
                                .size_full()
                                .child(grid::host(&self.table, &me)),
                        )
                        .into_any_element(),
                )
            }
        } else {
            None
        };
        body.children(content).into_any_element()
    }

    /// 第三步：将新增、修改、跳过多少，先自动备份，改动的是什么。
    fn render_confirm(&self, cx: &mut Context<Self>) -> AnyElement {
        let muted = cx.theme().muted_foreground;
        let text = self.confirm_text();
        let mut body = div()
            .id("std-import-confirm-step")
            .test_support()
            .flex_1()
            .min_h_0()
            .v_flex()
            .gap_2()
            .pt_2()
            .children(self.render_busy(cx))
            .children(problem_line_block(
                "std-import-problem",
                self.problem.as_deref(),
                cx,
            ))
            .child(
                div()
                    .id("std-import-confirm-text")
                    .test_support()
                    .flex_shrink_0()
                    .text_sm()
                    .aria_label(text.clone())
                    .child(text),
            )
            .child(
                div()
                    .id("std-import-backup-note")
                    .test_support()
                    .flex_shrink_0()
                    .text_sm()
                    .child(BACKUP_NOTE),
            );
        body = body.children(self.impact_notes().into_iter().map(|note| {
            div()
                .flex_shrink_0()
                .text_sm()
                .text_color(muted)
                .child(note.to_string())
        }));
        // 已封账月份的提醒排在最后、用橙色：上面几句灰字说的是"改的是什么"，这一句是提醒（橙 = 提醒）
        body = body.children(hint_line_block(
            "std-import-closed-month-note",
            self.closed_month_note(),
            cx,
        ));
        body.into_any_element()
    }

    /// 第四步：已导入多少、备份在哪里，右下角"去操作日志看记录"。
    fn render_done(&self, cx: &mut Context<Self>) -> AnyElement {
        let muted = cx.theme().muted_foreground;
        let done = self.result.as_ref().map(done_line).unwrap_or_default();
        let log = standard_button("std-import-log")
            .label("去操作日志看记录")
            .on_click(cx.listener(|this, _, window, cx| this.go_audit_log(window, cx)));
        div()
            .id("std-import-done-step")
            .test_support()
            .flex_1()
            .min_h_0()
            .v_flex()
            .gap_2()
            .pt_2()
            .child(
                div()
                    .id("std-import-done")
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
                    .child(self.backup_text()),
            )
            .child(
                div()
                    .flex_shrink_0()
                    .text_sm()
                    .text_color(muted)
                    .child(DONE_NOTE),
            )
            // 做完了也留一句已封账月份的提醒：这时候人才会去想"封了账的那几个月怎么办"
            .children(hint_line_block(
                "std-import-done-closed-note",
                self.done_closed_month_note(),
                cx,
            ))
            // 把按钮推到这一步的右下角
            .child(div().flex_1())
            .child(div().h_flex().justify_end().child(log))
            .into_any_element()
    }

    fn render_step(&self, cx: &mut Context<Self>) -> AnyElement {
        match self.step {
            Step::Pick => self.render_pick(cx),
            Step::Preview => self.render_preview(cx),
            Step::Confirm => self.render_confirm(cx),
            Step::Done => self.render_done(cx),
        }
    }
}

impl Render for StandardsImportWizard {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let me = cx.entity().downgrade();
        // 步骤条可以点回走过的步骤；后台做事时、做完之后不再让人回去
        let stepper = Stepper::new("std-import-steps")
            .selected_index(self.step.index())
            .items(STEPS.iter().map(|title| StepperItem::new().child(*title)))
            .disabled(self.busy || self.result.is_some())
            .on_click(move |step, _, cx| {
                let _ = me.update(cx, |wizard, cx| wizard.jump_to(Step::from_index(*step), cx));
            });
        // 根节点的编号不能叫 `std-import`：那是薪酬标准页面上"批量导入…"按钮的编号，向导叠在那一页上，同名就撞了
        div()
            .id("std-import-wizard")
            .test_support()
            .size_full()
            .v_flex()
            .gap_3()
            .p_4()
            .child(div().flex_shrink_0().child(stepper))
            .child(self.render_step(cx))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn preview(
        to_insert: usize,
        to_update: usize,
        to_skip: usize,
        problems: usize,
    ) -> SimpleImportPreview {
        SimpleImportPreview {
            file_name: "薪酬标准.xlsx".to_string(),
            sheet: "薪酬标准".to_string(),
            rows: to_insert + to_update + to_skip + problems,
            to_insert,
            to_update,
            to_skip,
            problems: (0..problems)
                .map(|ix| {
                    (
                        u32::try_from(ix + 2).expect("行号"),
                        format!("第 {ix} 行的问题"),
                    )
                })
                .collect(),
            has_errors: problems > 0,
        }
    }

    /// 汇总行先写文件名和工作表名，再写四种计数；"有问题"数的是问题清单的条数。
    #[test]
    fn the_summary_line_names_the_file_the_sheet_and_the_four_counts() {
        let line = summary_line(&preview(3, 2, 1, 4));
        assert_eq!(
            line,
            "文件 薪酬标准.xlsx · 工作表「薪酬标准」：新增 3 条 · 修改 2 条 · 跳过 1 条（和已有的一样） · 有问题 4 条"
        );
    }

    /// 确认和完成两句各带三个计数，都不写金额。
    #[test]
    fn the_confirm_and_done_lines_carry_the_counts_and_no_amounts() {
        let confirm = confirm_line(&preview(3, 2, 1, 0));
        assert_eq!(confirm, "将新增 3 条、修改 2 条，跳过 1 条。");
        let result = SimpleImportResult {
            backup: PathBuf::from("before-import-20270101-090000.db"),
            batch_id: 7,
            inserted: 3,
            updated: 2,
            skipped: 1,
        };
        assert_eq!(
            done_line(&result),
            "已导入：新增 3 条、修改 2 条、跳过 1 条。"
        );
    }

    /// 已封账月份的那一句里原样带着服务层手工保存后给的那句：两处说法不会各走各的。
    /// 提醒只在真的有东西要写时才有（新增、修改都为 0 就不提）。
    #[test]
    fn the_closed_month_note_keeps_the_service_hint_and_only_comes_with_a_write() {
        assert!(
            CLOSED_MONTH_NOTE.contains(hr_app::pay::standards::TRACEBACK_HINT),
            "{CLOSED_MONTH_NOTE}"
        );
        assert!(CLOSED_MONTH_NOTE.contains("补发或补扣"));
        for (inserted, updated, expected) in
            [(0, 0, false), (1, 0, true), (0, 1, true), (2, 3, true)]
        {
            assert_eq!(
                writes_anything(inserted, updated),
                expected,
                "新增 {inserted}、修改 {updated}"
            );
        }
    }
}
