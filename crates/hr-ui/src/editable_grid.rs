//! 可编辑表格（二期 WP22）：工资表要的那张表——双击改一格、Tab / Enter 跳格、Ctrl+V 整块粘贴的落点。
//!
//! **只给本 crate 的页面和测试用**（模块公开只是为了让 `tests/` 下的集成测试够得着），别的 crate 不许用。
//!
//! 组件管的是"手感"，不管业务：
//! - 列声明（[`GridColumn`]：只读或可编辑、对齐、宽度、固定在左边）、当前格、双击进入编辑、
//!   Tab / Enter 跳格并跳过只读列；不能编辑的行（本月不计发的人）交数据时不带原文，Tab、回车、粘贴都跳过它；
//! - 整块粘贴的解析和落点（[`parse_block`]、[`plan_paste`]）：从选中的格起铺开，只落进可编辑的格；
//! - 每确认一批改动就发 [`GridEvent::Commit`] 给页面，页面拿去走服务层的预览和写入，再用
//!   [`EditableGrid::set_rows`] 把新数据交回来，并告诉组件这一批收下了（[`EditableGrid::commit_accepted`]）
//!   还是被拦下了（[`EditableGrid::commit_rejected`]）；
//! - 合计行（[`EditableGrid::set_totals`]）：画在表格正下方，每一格和上面的列对齐；
//! - 页面要自己画的格（"本月计发"的开关、带图标的姓名）：[`EditableGrid::set_painter`]。
//!
//! 正在编辑的那一格没有"草稿"：换行集（[`EditableGrid::set_rows`]，多半是切月份）时组件一律收掉编辑框、不提交，
//! 还没发给页面的提交也不再发（界面分册 2.1.4）。页面要在切月份之前保住使用者打的字，就先
//! [`EditableGrid::request_commit`]、等 [`EditableGrid::pending`] 清了再换行；没接 [`GridEvent::Commit`] 的页面
//! 不要交可编辑的格（交成只读）——打的字只会在编辑框里等一个不会来的回话。
//!
//! 校验、写库、撤销栈、粘贴预览都不在组件里（界面分册 3.1；`docs/phase2-dev/grid-spike.md` 第九节）。
//! 做法来自小验证（`spikes/p0-validation/src/editable.rs`），它踩到过的坑在这里逐条保留，注释里写着出自第几节。
//!
//! 页面怎么用：
//!
//! ```ignore
//! let grid = cx.new(|cx| EditableGrid::new(columns, "pay", window, cx));
//! cx.subscribe_in(&grid, window, |page, _, event: &GridEvent, window, cx| page.on_grid(event, window, cx)).detach();
//! // 渲染：卡片 .flex_1().min_h_0().child(grid.clone())，卡片外面不要再套块容器
//! ```

mod delegate;
mod plan;
mod totals;

use std::ops::Range;
use std::sync::Arc;

use gpui_kit::base::ElementExt as _;
use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::component::table::{DataTable, TableEvent, TableState};
use gpui_kit::component::{Sizable as _, StyledExt as _, Theme};
use gpui_kit::{
    AnyElement, App, AppContext, Context, ElementId, Entity, Focusable as _, InteractiveElement,
    IntoElement, KeyBinding, ParentElement, Pixels, Render, Styled, Window, div, px,
};

use crate::metrics::{HEADER_ROW_HEIGHT, ROW_HEIGHT};
use crate::table_fit;

pub use plan::{GridChange, PastePlan, next_editable, next_in_column, parse_block, plan_paste};
pub use totals::TotalCell;

use delegate::GridDelegate;
use totals::{TotalsGeometry, totals_row};

/// 表格这一层的按键上下文：设在 `DataTable` 外面那层容器上（它是表格的上级）。
const GRID_CONTEXT: &str = "EditableGrid";
/// 单元格编辑框外面那层的按键上下文。它在 `DataTable` 的里面，Esc 在这里先被接住，
/// 到不了组件库表格自己的"Esc 清选择"（小验证第三节 3.1，见 [`GridDelegate::render_editor`]）。
const CELL_EDITOR_CONTEXT: &str = "EditableCellEditor";

// 表格这一层的动作：Tab / Shift+Tab（确认并跳格）、Ctrl+V（粘贴）、Ctrl+Z / Ctrl+Y（交给页面的撤销重做）、
// 编辑框里的 Esc（取消这一格的修改）。
gpui_kit::actions!(
    editable_grid,
    [
        GridTabNext,
        GridTabPrev,
        GridPaste,
        GridUndo,
        GridRedo,
        GridEscape
    ]
);

/// 记着按键绑定已经注册过。绑定跟着应用走，一张表注册一次就够。
struct KeysBound;

impl gpui_kit::Global for KeysBound {}

/// 注册可编辑表格的按键绑定。
///
/// [`EditableGrid::new`] 会调用它，页面不必自己调。单独成一个函数是为了和外壳的快捷键一样集中在一处；
/// 没有并进 `crate::init` 是因为那个函数和外壳的 `init` 不归本包改（总纲 4.2：`lib.rs` 只加一行模块声明）。
pub fn init(cx: &mut App) {
    if cx.has_global::<KeysBound>() {
        return;
    }
    cx.bind_keys([
        KeyBinding::new("tab", GridTabNext, Some(GRID_CONTEXT)),
        KeyBinding::new("shift-tab", GridTabPrev, Some(GRID_CONTEXT)),
        KeyBinding::new("ctrl-v", GridPaste, Some(GRID_CONTEXT)),
        KeyBinding::new("ctrl-z", GridUndo, Some(GRID_CONTEXT)),
        KeyBinding::new("ctrl-y", GridRedo, Some(GRID_CONTEXT)),
        KeyBinding::new("escape", GridEscape, Some(CELL_EDITOR_CONTEXT)),
    ]);
    cx.set_global(KeysBound);
}

/// 单元格编辑框的元素编号："前缀-行-列"。同一时刻只有一个编辑框，所以不会重复；
/// 前缀由页面给，同屏两张表（做法 B 的对话框）用不同的前缀。
pub fn cell_input_id(prefix: &str, row: usize, col: usize) -> ElementId {
    ElementId::from(format!("{prefix}-cell-{row}-{col}"))
}

/// 一列里放什么。只决定默认的对齐；显示的文字由页面排好交进来。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GridKind {
    /// 文字（备注）。
    Text,
    /// 金额：默认右对齐。
    Amount,
}

/// 一列的对齐方式。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GridAlign {
    /// 左对齐（文字）。
    Left,
    /// 右对齐（数字）。
    Right,
}

/// 一列的声明：键、列名、基准宽度（也是最窄宽度）、对齐、能不能改、固定不固定。
///
/// 列名多半在运行时才知道（工资项目的名称使用者可以改），所以是 `String`。
#[derive(Debug, Clone, PartialEq)]
pub struct GridColumn {
    /// 列的键（工资项目的编码这类稳定的标识），页面靠它认出是哪一列。
    pub key: String,
    /// 列名（表头上显示的文字）。
    pub title: String,
    /// 基准宽度（像素）。表格比各列之和宽时按它的比例分多出来的宽度，窄时保持它、横向滚动。
    pub base: f32,
    /// 文字在这一格里靠左还是靠右。
    pub align: GridAlign,
    /// 能不能双击修改、粘贴时写不写。只读列默认选不中，方向键和 Tab 都跳过。
    pub editable: bool,
    /// 只读列能不能被点选。默认不能；社保的五格计算列是 true——它们是按基数和比例算出来的、不能直接改，
    /// 个别要改数的走"选中那一格 → 工具条「改为手工数…」"（2026-12-26 修：原来只读列一律选不中，
    /// 这个入口在真人手里永远出不来，自动测试直接调 [`Self::select_cell`] 才是通的）。
    pub selectable: bool,
    /// 固定在左边，不随横向滚动。固定的列必须排在最前（组件库的要求）。
    pub fixed: bool,
    /// 这一列放什么（文字或金额）；组件只用它定默认对齐，页面按它分支用。
    pub kind: GridKind,
    /// 等宽字体（工号、编码），上下行容易对齐。
    pub mono: bool,
    /// 铺浅灰底（只读的公式列、档案列）。默认只有"只读且不固定"的列铺。
    pub shaded: bool,
}

impl GridColumn {
    /// 只读、左对齐的一列。
    pub fn new(key: impl Into<String>, title: impl Into<String>, base: f32) -> Self {
        Self {
            key: key.into(),
            title: title.into(),
            base,
            align: GridAlign::Left,
            editable: false,
            selectable: false,
            fixed: false,
            kind: GridKind::Text,
            mono: false,
            shaded: true,
        }
    }

    /// 只读、右对齐的一列（数字）。
    pub fn right(key: impl Into<String>, title: impl Into<String>, base: f32) -> Self {
        Self::new(key, title, base).align(GridAlign::Right)
    }

    /// 可编辑的列（白底）。
    pub fn editable(mut self) -> Self {
        self.editable = true;
        self.shaded = false;
        self
    }

    /// 只读、但可以被点选：点它只是选中，双击改不了。给社保的五格计算列用
    /// （覆盖录入的入口是"选中那一格"，见字段说明）。
    pub fn selectable(mut self) -> Self {
        self.selectable = true;
        self
    }

    /// 右对齐。
    pub fn align(mut self, align: GridAlign) -> Self {
        self.align = align;
        self
    }

    /// 固定在左边。固定的列必须排在最前。
    pub fn fixed_left(mut self) -> Self {
        self.fixed = true;
        // 固定列是工号、姓名这类档案列，铺灰底会在滚动区左边多出一条色带
        self.shaded = false;
        self
    }

    /// 记下这一列放什么（文字或金额），页面按它分支用。
    pub fn kind(mut self, kind: GridKind) -> Self {
        if kind == GridKind::Amount {
            self.align = GridAlign::Right;
        }
        self.kind = kind;
        self
    }

    /// 等宽字体。
    pub fn mono(mut self) -> Self {
        self.mono = true;
        self
    }

    /// 要不要铺浅灰底。
    pub fn shaded(mut self, shaded: bool) -> Self {
        self.shaded = shaded;
        self
    }
}

/// 一格文字的样子。语义按规范约定：红 = 错误与不可逆。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum CellLook {
    /// 普通文字。
    #[default]
    Normal,
    /// 次要色：补充说明。
    Muted,
    /// 红色：实发为负、错误。
    Danger,
    /// 等宽字体。
    Mono,
}

/// 一格的数据：表格里显示的文字，和编辑框里的原文。
///
/// 显示一律由页面排好（金额用 `hr_domain::money::format_cents`，界面不在这里算）；原文是存库的文字
/// （如 `1234.56`），也是进入编辑时输入框里的内容。`edit` 是 `None` 的格只读——哪怕所在的列声明成可编辑
/// （本月不计发的人、已封账月份的格都这样交进来）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GridCell {
    /// 表格里显示的文字；空串显示成次要色的"—"。
    pub display: String,
    /// 编辑框里的原文；`None` 表示这一格只读。
    pub edit: Option<String>,
    /// 文字的样子（次要色、红字、等宽字体）。
    pub look: CellLook,
}

impl GridCell {
    /// 只读的一格文字。
    pub fn text(display: impl Into<String>) -> Self {
        Self {
            display: display.into(),
            edit: None,
            look: CellLook::Normal,
        }
    }

    /// 可编辑的一格：显示的文字和编辑框里的原文可以不一样（`1,234.56` 和 `1234.56`）。
    pub fn editable(display: impl Into<String>, edit: impl Into<String>) -> Self {
        Self {
            display: display.into(),
            edit: Some(edit.into()),
            look: CellLook::Normal,
        }
    }

    /// 没有内容的一格：显示"—"，编辑框里是空的。
    pub fn empty() -> Self {
        Self::editable("", "")
    }

    /// 文字的样子。
    pub fn look(mut self, look: CellLook) -> Self {
        self.look = look;
        self
    }
}

/// 一行的数据。
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct GridRow {
    /// 各格，顺序与列一致。
    pub cells: Vec<GridCell>,
    /// 整行文字用次要色（本月不计发的人）。
    pub dimmed: bool,
}

/// 页面替某一格自己画内容时拿到的信息。
pub struct CellPaint<'a> {
    /// 第几行。
    pub row: usize,
    /// 第几列。
    pub col: usize,
    /// 这一格的数据。
    pub cell: &'a GridCell,
    /// 这一行是不是整行变灰的那一种。
    pub dimmed: bool,
    /// 现在的主题：颜色从这里取，不手写色值。
    pub theme: &'a Theme,
}

/// 页面替某些格自己画内容的回调（"本月计发"的开关、带图标的名字）：返回 `Some` 就用它代替默认画法。
/// 正在编辑的格不问页面，组件自己画编辑框。
pub type PaintCell = Arc<dyn Fn(&CellPaint<'_>) -> Option<AnyElement>>;

/// 组件发给页面的事件。组件事件的订阅回调要等当前界面事务结束才触发。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GridEvent {
    /// 使用者确认了一格，等页面裁定：一批就是这一格（行、列、原文）。页面走服务层的预览和写入，再回
    /// [`EditableGrid::commit_accepted`] 或 [`EditableGrid::commit_rejected`]；回话之前组件停在编辑状态。
    /// 文字没变的确认不发事件。事件排在这一轮效果处理的下一步才发：这一轮里页面就换了行集的话不再发
    /// （那一格已经不属于现在的行，见 [`EditableGrid::set_rows`]）。
    Commit(Vec<GridChange>),
    /// 使用者按了 Ctrl+V（或页面替他调了 [`EditableGrid::paste_text`]）：剪贴板的文本、选中的格、
    /// 算好的落点（只含写得进的格）。页面拿去走服务层的预览、弹预览，确认后才写入——组件这里什么都不写。
    Paste {
        text: String,
        anchor: (usize, usize),
        plan: PastePlan,
    },
    /// 当前格变了；`None` 是清掉了选择。
    Move(Option<(usize, usize)>),
    /// 不在编辑时按了 Ctrl+Z / Ctrl+Y。撤销、重做是页面自己的事（总纲 3.7）；
    /// 编辑中按下去是输入框自己的撤销，不会发这两个事件。
    Undo,
    Redo,
    /// 要给使用者看的一句话（"剪贴板里没有文本"这类），页面拿去弹通知。
    Notice(String),
}

/// 确认一格之后往哪走。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Step {
    /// 留在原地（点到别处、失焦、页面要求先确认）。焦点已经在别处或者由页面处理，不碰。
    Stay,
    /// 留在原地，但编辑框已经看不见了（被滚出视野）：光标交回表格，否则按键没有去处。
    ScrolledAway,
    /// 回车：往下第一个还能编辑的格。
    Down,
    /// Tab：右边下一个可编辑的格，行尾转到下一行。
    Next,
    /// Shift+Tab：反着来。
    Prev,
}

/// 记下、等着发出去或者等页面回话的那一格。
struct Pending {
    cell: (usize, usize),
    text: String,
    step: Step,
    /// `Commit` 发给页面了没有。发出去之前行集一换，这一格就不属于现在的行了：记录作废，不再发。
    delivered: bool,
}

/// 可编辑表格。建好之后当作一个元素放进卡片（卡片 `.flex_1().min_h_0()`），它自己就是一期的
/// `table_fit::host`：表格有高度、列宽跟着伸缩。
pub struct EditableGrid {
    table: Entity<TableState<GridDelegate>>,
    input: Entity<InputState>,
    pending: Option<Pending>,
    /// 页面拦下上一批改动时给的原因。页面自己拿去画在底部说明行；文字一改就清掉。
    problem: Option<String>,
    /// 整表只读（已封账或已作废的月份）：不进编辑、不粘贴。
    read_only: bool,
    prefix: String,
    /// 页面交来的合计行；`None` 不画。画在表格的正下方（[`totals_row`]）。
    totals: Option<Vec<TotalCell>>,
    /// 合计行滚动视口的宽度（排版之后才知道，首帧之前是 0）。半露在视口两边的列不画合计，
    /// 免得露出半截数字；见 [`totals_row`]。
    totals_viewport: Pixels,
    /// 上一次报给页面的当前格，用来只在它真的变了时才报 [`GridEvent::Move`]。
    reported_cell: Option<(usize, usize)>,
    /// 组件刚自己跳进了视野外的一格（Tab、回车、页面的 `begin_edit`），表格已经接到滚动的请求。表格记下的
    /// 可见范围要到下一次排版才跟上新的滚动位置，在那之前不能拿它判断"滚出视野"（会把刚跳进来的格当成
    /// 滚出去了）。标记在排版之后由 [`EditableGrid::render`] 末尾的钩子放下；编辑结束也放下。
    jumped: bool,
}

impl gpui_kit::EventEmitter<GridEvent> for EditableGrid {}

impl EditableGrid {
    /// 建一张表。`prefix` 用在元素编号上（编辑框的编号是"前缀-行-列"，合计格是"前缀-合计-列"），
    /// 同屏有几张表就用几个不同的前缀。
    pub fn new(
        columns: Vec<GridColumn>,
        prefix: impl Into<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        // 按键绑定只注册一次；建第一张表时注册，之后页面不必管
        init(cx);
        let prefix = prefix.into();
        let input = cx.new(|cx| InputState::new(window, cx));
        let grid = cx.weak_entity();
        let table = cx.new(|cx| {
            TableState::new(
                GridDelegate::new(columns, prefix.clone(), input.clone(), grid),
                window,
                cx,
            )
            // 开单元格选择才有选中格、双击的事件；关掉行选择和组件库自动加的行首列
            //（界面分册 2.1.2：行选择开着时，再点一次已选中的格会升级成选整行）
            .cell_selectable(true)
            .row_selectable(false)
            .col_selectable(false)
            .row_header(false)
            .sortable(false)
        });
        cx.subscribe_in(&input, window, |this, _, event: &InputEvent, window, cx| {
            this.on_input_event(event, window, cx)
        })
        .detach();
        cx.subscribe_in(&table, window, |this, _, event: &TableEvent, window, cx| {
            this.on_table_event(event, window, cx)
        })
        .detach();
        // 表格一通知（横向滚动也是它自己通知的）就看一眼正在编辑的格还在不在视野里：
        // 被滚出去的格输入框不再画出来、按键没有去处，所以这时就确认（小验证第三节 3.3）
        cx.observe_in(&table, window, |this, _, window, cx| {
            this.commit_if_scrolled_away(window, cx);
            cx.notify();
        })
        .detach();
        Self {
            table,
            input,
            pending: None,
            problem: None,
            read_only: false,
            prefix,
            totals: None,
            totals_viewport: px(0.),
            reported_cell: None,
            jumped: false,
        }
    }

    // --- 页面交数据、下命令 -----------------------------------------------------

    /// 换掉全部的行。每一行的格数要和列数一致。
    ///
    /// 正在编辑的格一律收掉编辑框（被拦下、还在改的那一格也是）。换行集多半是切月份、重取名单：编辑框里没提交的
    /// 文字是旧数据的，留着的话就挂在新数据同一位置的格上，再按回车就按新的（行、列）交上去，会写到别人头上
    /// （界面分册 2.1.4、6.4"没保存就切走"点名的边界）。所以编辑中有没提交的文字时不要换行集：要保住它，页面换行
    /// 之前先 [`Self::request_commit`]、等 [`Self::pending`] 清了再换行；没接 [`GridEvent::Commit`] 的页面不要交
    /// 可编辑的格。上一套行留下的原因（[`Self::problem`]）也一并清掉；选中的格不在新的行集里了（重取名单之后
    /// 人少了）就清掉选择、报 [`GridEvent::Move`]（`None`）。换行时还没了结的提交分两种：
    /// - 还没发给页面的（页面要求提交之后没等裁定、同一轮里就换了行集）：当场作废，`Commit` 不再发——那一格已经
    ///   不属于现在的行，页面要是拿到了它，会按"现在的月份"去写。文字不要了，也不提交。
    /// - 已经发给页面、页面还没回话的：记录留到这一轮更新结束，页面在同一轮里接着调 [`Self::commit_accepted`]
    ///   跳到下一格（下一格的原文从新数据里读），或者 [`Self::commit_rejected`]——这时编辑框已经被收掉，不恢复，
    ///   只把原因留给页面。隔了一轮才回话的不算：记录已经作废，回话什么都不做。
    pub fn set_rows(&mut self, rows: Vec<GridRow>, cx: &mut Context<Self>) {
        let column_count = self.column_count(cx);
        debug_assert!(
            column_count == 0 || rows.iter().all(|row| row.cells.len() == column_count),
            "每一行的格数要和列数一致"
        );
        if self.editing_cell(cx).is_some() {
            self.end_editing(cx);
        }
        // 上一套行留下的原因不作数了（拦下之后回话那一轮是先换行集再回话的，原因在后面才留，不受影响）
        self.problem = None;
        if let Some(pending) = self.pending.as_ref() {
            if !pending.delivered {
                // 还没发给页面的提交：那一格已经不属于现在的行了，当场作废（deliver_commit 到时候什么都不发）
                self.pending = None;
            } else {
                // 记录只留到这一轮结束：页面写完库交回新数据，紧接着（同一轮里）就裁定。隔了一轮还没回话的
                // （页面没接 Commit，或者校验还没做完就换了行集），再回话就串到新行集上了，所以作废。
                // 只作废这一条：同一轮里之后新交的格不归它管
                let cell = pending.cell;
                let text = pending.text.clone();
                let grid = cx.weak_entity();
                cx.defer(move |cx| {
                    if let Some(grid) = grid.upgrade() {
                        grid.update(cx, |grid, _| {
                            let same = grid.pending.as_ref().is_some_and(|pending| {
                                pending.delivered && pending.cell == cell && pending.text == text
                            });
                            if same {
                                grid.pending = None;
                            }
                        });
                    }
                });
            }
        }
        self.table.update(cx, |table, cx| {
            let delegate = table.delegate_mut();
            let rows_count = rows.len();
            delegate.rows = rows;
            table.refresh(cx);
            // 选中的格不在新的行集里了（重取名单之后人少了）：清掉选择，不然 Ctrl+V 会从一个不存在的格起铺开
            let outside = table
                .selected_cell()
                .is_some_and(|(row, col)| row >= rows_count || col >= column_count);
            if outside {
                table.clear_selection(cx);
            }
        });
        cx.notify();
    }

    /// 整表只读（已封账或已作废的月份）：不进编辑、不粘贴。正在编辑的那一格取消掉。
    pub fn set_read_only(&mut self, read_only: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.read_only = read_only;
        if read_only && self.editing_cell(cx).is_some() {
            self.cancel_edit(window, cx);
        }
        cx.notify();
    }

    /// 整表是不是只读。
    pub fn is_read_only(&self) -> bool {
        self.read_only
    }

    /// 页面替某些格自己画内容（开关、带图标的姓名）。`None` 恢复默认画法。
    pub fn set_painter(&mut self, painter: Option<PaintCell>, cx: &mut Context<Self>) {
        self.table.update(cx, |table, cx| {
            table.delegate_mut().painter = painter;
            table.refresh(cx);
        });
        cx.notify();
    }

    /// 交来合计行：画在表格的正下方，每一格和上面的列对齐（[`totals_row`]）。`None` 不画。
    /// 合计由页面算好（服务层给的总数），组件只管对齐。
    pub fn set_totals(&mut self, cells: Option<Vec<TotalCell>>, cx: &mut Context<Self>) {
        self.totals = cells;
        cx.notify();
    }

    /// 页面在裁定之前拿到的那一格（行、列、原文）；没有在等的是 `None`。
    pub fn pending(&self) -> Option<GridChange> {
        self.pending.as_ref().map(|pending| GridChange {
            row: pending.cell.0,
            col: pending.cell.1,
            text: pending.text.clone(),
        })
    }

    /// 页面上一回拦下改动时给的原因；没拦过是 `None`。
    pub fn problem(&self) -> Option<String> {
        self.problem.clone()
    }

    // --- 读状态（界面测试、自动截图用） -------------------------------------------

    /// 正在编辑的格。
    pub fn editing_cell(&self, cx: &App) -> Option<(usize, usize)> {
        self.table.read(cx).delegate().editing
    }

    /// 编辑框里现在的文字。
    pub fn editing_value(&self, cx: &App) -> String {
        self.input.read(cx).value().to_string()
    }

    /// 现在选中的格。
    pub fn selected_cell(&self, cx: &App) -> Option<(usize, usize)> {
        self.table.read(cx).selected_cell()
    }

    /// 键盘焦点是不是在表格上。
    pub fn table_is_focused(&self, window: &Window, cx: &App) -> bool {
        self.table.read(cx).focus_handle(cx).is_focused(window)
    }

    /// 这一格现在写不写得进：列声明成可编辑、这一格带了原文、整表不只读。
    pub fn cell_editable(&self, row: usize, col: usize, cx: &App) -> bool {
        !self.read_only && self.edit_text(row, col, cx).is_some()
    }

    /// 这一列在组件库里会不会被点选：可编辑的列、或页面点名可选的只读列（社保的五格计算列）会。
    /// 界面测试靠它确认"真人点社保格能选中、工具条才出「改为手工数…」"这条路是通的——
    /// 2026-12-26 之前只读列一律选不中，按钮在真人手里永远出不来。
    pub fn column_selectable(&self, col: usize, cx: &App) -> bool {
        let delegate = self.table.read(cx).delegate();
        delegate
            .columns
            .get(col)
            .is_some_and(|spec| spec.editable || spec.selectable)
    }

    /// 这一格编辑框里的原文（存库的文字）；只读的格或越界是 `None`。
    pub fn edit_text(&self, row: usize, col: usize, cx: &App) -> Option<String> {
        let delegate = self.table.read(cx).delegate();
        if !delegate.columns.get(col)?.editable {
            return None;
        }
        delegate.rows.get(row)?.cells.get(col)?.edit.clone()
    }

    /// 这一格显示的文字。
    pub fn cell_display(&self, row: usize, col: usize, cx: &App) -> Option<String> {
        let delegate = self.table.read(cx).delegate();
        Some(delegate.rows.get(row)?.cells.get(col)?.display.clone())
    }

    /// 行数。
    pub fn row_count(&self, cx: &App) -> usize {
        self.table.read(cx).delegate().rows.len()
    }

    /// 列数。
    pub fn column_count(&self, cx: &App) -> usize {
        self.table.read(cx).delegate().columns.len()
    }

    /// 第 `col` 列的声明。
    pub fn column(&self, col: usize, cx: &App) -> Option<GridColumn> {
        self.table.read(cx).delegate().columns.get(col).cloned()
    }

    /// 固定在左边的列数（固定的列必须排在最前）。
    pub fn fixed_column_count(&self, cx: &App) -> usize {
        self.table
            .read(cx)
            .delegate()
            .columns
            .iter()
            .take_while(|column| column.fixed)
            .count()
    }

    /// 横向滚动现在滚了多远（像素，0 表示在最左边）。
    pub fn horizontal_scroll(&self, cx: &App) -> Pixels {
        -self.table.read(cx).horizontal_scroll_handle.offset().x
    }

    /// 横向最多能滚多远（上一帧排版记下的值；表格没画过时是 0）。
    pub fn max_horizontal_scroll(&self, cx: &App) -> Pixels {
        self.table.read(cx).horizontal_scroll_handle.max_offset().x
    }

    /// 第 `col` 列现在画多宽。
    pub fn column_width(&self, col: usize, cx: &App) -> Option<Pixels> {
        self.table.read(cx).col_width(col)
    }

    /// 滚动区里组件库画出来的列（绝对列号）：两头各多留两列屏幕外的也画，所以"在不在屏幕上"不能只看它；
    /// 固定列不在这个范围里。
    pub fn visible_columns(&self, cx: &App) -> Range<usize> {
        let range = self.table.read(cx).visible_range().cols().clone();
        let fixed = self.fixed_column_count(cx);
        fixed + range.start..fixed + range.end
    }

    // --- 编辑 -------------------------------------------------------------------

    /// 让某一格进入编辑状态：输入框里是原文、光标在框里。只读的格、整表只读时不进，返回 `false`。
    pub fn begin_edit(
        &mut self,
        row: usize,
        col: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if !self.cell_editable(row, col, cx) {
            return false;
        }
        let current = self.edit_text(row, col, cx).unwrap_or_default();
        self.input.update(cx, |input, cx| {
            input.set_value(current, window, cx);
            input.focus(window, cx);
        });
        // 这一格现在不在可见范围里：下面让表格滚过去。滚动要到下一次排版才生效，表格记下的可见范围也是；
        // 这期间表格每通知一次，`commit_if_scrolled_away` 都会来看一眼，拿旧范围判断就会把刚跳进来的格当成
        // 滚出视野、把编辑收掉。先竖起标记挡住，排版之后再放下（见 [`Self::jumped`]）。可见范围要在请求
        // 滚动之前读：这时读到的范围和当前的滚动位置对得上，跳进去的格在不在视野里才算得准
        self.jumped = !self.cell_in_view(row, col, cx);
        self.table.update(cx, |table, cx| {
            table.delegate_mut().editing = Some((row, col));
            table.delegate_mut().editing_error = false;
            table.set_selected_cell(row, col, cx);
            // 跳进来的格可能在横向滚动看不见的列上，或者在视野外的行上
            table.scroll_to_row(row, cx);
            table.scroll_to_col(col, cx);
        });
        self.pending = None;
        self.problem = None;
        cx.notify();
        true
    }

    /// 改写编辑框里的文字（自动截图和界面测试用；真人打字走输入框自己的路径）。
    pub fn set_editing_value(&mut self, value: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.input.update(cx, |input, cx| {
            input.set_value(value.to_string(), window, cx)
        });
    }

    /// 取消编辑：这一格的修改不要了，保持选中，光标回到表格。没在编辑时只把等不到回话的记录丢掉。
    pub fn cancel_edit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.pending = None;
        self.problem = None;
        let Some((row, col)) = self.editing_cell(cx) else {
            return;
        };
        self.end_editing(cx);
        // 先结束编辑再移走焦点：之后输入框的失焦事件看到没有在编辑的格，就不会把值写回去
        self.table
            .update(cx, |table, cx| table.set_selected_cell(row, col, cx));
        self.focus_table(window, cx);
        cx.notify();
    }

    /// 页面在离开之前（切月份、切页面）要求把正在编辑的那一格先交出来裁定：等同使用者在别处按了一下。
    /// 没在编辑、或文字没改时什么都不发。发了之后看 [`Self::pending`]：有在等的就先别换行集，等裁定之后再换
    /// （[`Self::set_rows`] 会把编辑框收掉；提交还没发出去就换行集的话，它就作废、不发了，文字也不要了）。
    pub fn request_commit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.commit_and_move(Step::Stay, window, cx);
    }

    /// 页面收下了一格（服务层写好了）：结束这一格的编辑，按使用者确认时的方式跳到下一格。
    /// 要先 [`Self::set_rows`] 交回新数据、在同一个更新里接着调它——下一格的原文从新数据里读。
    /// 隔了一个更新再调，记录已经作废（见 [`Self::set_rows`]），什么都不做。
    pub fn commit_accepted(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(pending) = self.pending.take() else {
            return;
        };
        self.problem = None;
        self.end_editing(cx);
        self.move_on(pending.cell, pending.step, window, cx);
    }

    /// 页面拦下了这一格（服务层说有问题）：留在编辑状态，编辑框描红；原因页面自己拿去显示
    /// （[`Self::problem`] 也留着）。使用者改了文字，红框就消掉。
    ///
    /// 拦下时不要先 [`Self::set_rows`]：编辑框已经被收掉的话组件不恢复它，这一格当作不要了，只把原因留给页面
    /// （[`Self::problem`]）。换了行集之后，那一格的文字属于上一套行，恢复出来就挂到了新行集的同一格上；
    /// 行数变少时那一格干脆不在了，会留下一个指向不存在的格的编辑状态。
    pub fn commit_rejected(&mut self, problem: impl Into<String>, cx: &mut Context<Self>) {
        if self.pending.take().is_none() {
            return;
        }
        self.problem = Some(problem.into());
        if self.editing_cell(cx).is_some() {
            self.table.update(cx, |table, cx| {
                table.delegate_mut().editing_error = true;
                cx.notify();
            });
        }
        cx.notify();
    }

    /// 把光标交回表格。对话框关掉、编辑结束之后要这样做，否则下一次 Ctrl+V 没有去处
    /// （小验证第九节"让表格拿到键盘焦点"）。
    pub fn focus_table(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let handle = self.table.read(cx).focus_handle(cx);
        window.focus(&handle, cx);
    }

    // --- 粘贴 -------------------------------------------------------------------

    /// 读系统剪贴板里的文本，算落点，发给页面。剪贴板里没有文本时只发一句提示。
    pub fn paste_from_clipboard(&mut self, cx: &mut Context<Self>) {
        let Some(text) = cx.read_from_clipboard().and_then(|item| item.text()) else {
            cx.emit(GridEvent::Notice(
                "剪贴板里没有文本，请先在 Excel 里选中区域并复制".to_string(),
            ));
            return;
        };
        self.paste_text(&text, cx);
    }

    /// 从选中的格（没选中时是第 0 行第一个可编辑的列）起铺开一块文本，把落点发给页面；
    /// 写不写、怎么校验由页面决定。正在编辑、整表只读时不发。
    pub fn paste_text(&mut self, text: &str, cx: &mut Context<Self>) {
        if self.read_only || self.editing_cell(cx).is_some() {
            return;
        }
        let anchor = self
            .selected_cell(cx)
            .unwrap_or_else(|| (0, self.first_editable_column(cx)));
        let plan = self.plan_paste(text, anchor, cx);
        if plan.cells.is_empty() && plan.skipped == 0 {
            cx.emit(GridEvent::Notice("剪贴板里没有可粘贴的内容".to_string()));
            return;
        }
        cx.emit(GridEvent::Paste {
            text: text.to_string(),
            anchor,
            plan,
        });
    }

    /// 算一块文本从 `anchor` 起铺开的落点（页面做预览时也可以自己调）。
    pub fn plan_paste(&self, text: &str, anchor: (usize, usize), cx: &App) -> PastePlan {
        let delegate = self.table.read(cx).delegate();
        plan_paste(
            text,
            anchor,
            &delegate.columns,
            delegate.rows.len(),
            |row, col| self.cell_editable(row, col, cx),
        )
    }

    fn first_editable_column(&self, cx: &App) -> usize {
        let delegate = self.table.read(cx).delegate();
        (0..delegate.columns.len())
            .find(|&col| delegate.columns[col].editable)
            .unwrap_or(delegate.columns.len())
    }

    // --- 滚动、选中（自动截图和界面测试用；真人操作走组件库） --------------------------

    /// 选中一格，并把它滚进视野。
    pub fn select_cell(&mut self, row: usize, col: usize, cx: &mut Context<Self>) {
        self.table.update(cx, |table, cx| {
            table.set_selected_cell(row, col, cx);
            table.scroll_to_row(row, cx);
            table.scroll_to_col(col, cx);
        });
        cx.notify();
    }

    /// 把某一列滚进视野。
    pub fn scroll_to_column(&mut self, col: usize, cx: &mut Context<Self>) {
        self.table
            .update(cx, |table, cx| table.scroll_to_col(col, cx));
        cx.notify();
    }

    /// 纵向滚到最后一行、让它落在视口顶部。
    pub fn scroll_to_bottom(&mut self, cx: &mut Context<Self>) {
        let last = self.row_count(cx).saturating_sub(1);
        self.table
            .update(cx, |table, cx| table.scroll_to_row(last, cx));
        cx.notify();
    }

    /// 横向滚到给定的距离（像素，正数）。调用方自己保证不超出能滚的范围。
    pub fn scroll_horizontally_to(&mut self, scrolled: f32, cx: &mut Context<Self>) {
        self.table.update(cx, |table, cx| {
            let mut offset = table.horizontal_scroll_handle.offset();
            offset.x = px(-scrolled);
            table.horizontal_scroll_handle.set_offset(offset);
            cx.notify();
        });
        cx.notify();
    }

    /// 滚到最右边：偏移设成上一帧记下的最大偏移。不设超界的值——组件库要到滚动容器排版时才把超界的
    /// 偏移夹回来，在那之前表格的兄弟元素（合计行）会按超界的偏移画（小验证第五节）。
    /// 调用之前表格至少要画过一帧，否则最大偏移还是 0。
    pub fn scroll_to_far_right(&mut self, cx: &mut Context<Self>) {
        self.table.update(cx, |table, cx| {
            let mut offset = table.horizontal_scroll_handle.offset();
            offset.x = -table.horizontal_scroll_handle.max_offset().x;
            table.horizontal_scroll_handle.set_offset(offset);
            cx.notify();
        });
        cx.notify();
    }

    // --- 内部：事件与编辑 ----------------------------------------------------------

    fn on_table_event(&mut self, event: &TableEvent, window: &mut Window, cx: &mut Context<Self>) {
        match event {
            TableEvent::DoubleClickedCell(row, col) => {
                self.begin_edit(*row, *col, window, cx);
            }
            // 双击、进入编辑都会把同一格再选一次：只在当前格真的变了时才报
            TableEvent::SelectCell(row, col) => {
                if self.reported_cell != Some((*row, *col)) {
                    self.reported_cell = Some((*row, *col));
                    cx.emit(GridEvent::Move(self.reported_cell));
                }
            }
            TableEvent::ClearSelection => {
                if self.reported_cell.take().is_some() {
                    cx.emit(GridEvent::Move(None));
                }
            }
            // 使用者拖完列边界：记住新的宽度，其余各列相应让位（一期的 table_fit::after_column_resize）
            TableEvent::ColumnWidthsChanged(widths) => {
                table_fit::after_column_resize(&self.table, widths, cx);
            }
            _ => {}
        }
        cx.notify();
    }

    fn on_input_event(&mut self, event: &InputEvent, window: &mut Window, cx: &mut Context<Self>) {
        match event {
            // 单行输入框按回车只发事件、不吞按键：确认，往下走
            InputEvent::PressEnter { .. } => self.commit_and_move(Step::Down, window, cx),
            // 焦点离开编辑框也提交（第 0 期的做法），免得点到别处时丢掉刚输入的值
            InputEvent::Blur => self.commit_on_leaving(Step::Stay, window, cx),
            // 文字一改就清掉红框和上一次的原因（程序填值不发这个事件）
            InputEvent::Change => {
                self.problem = None;
                self.table.update(cx, |table, cx| {
                    if table.delegate_mut().editing_error {
                        table.delegate_mut().editing_error = false;
                        table.refresh(cx);
                    }
                });
            }
            InputEvent::Focus => {}
        }
        cx.notify();
    }

    /// 鼠标在编辑框外面按下：提交这一格（编辑框宿主层的监听，小验证第三节 3.2）。
    fn click_outside_editor(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.commit_on_leaving(Step::Stay, window, cx);
    }

    /// 使用者没有明确确认、只是要离开这一格（点到别处、失焦、被滚出视野）时的提交，`step` 说明是哪一种。
    /// 已经交出去等裁定的、和刚被页面拦下而文字没再变的，都不再交一遍：拦下的那一格要改了文字再确认
    /// （回车、Tab 照常重新交）。
    fn commit_on_leaving(&mut self, step: Step, window: &mut Window, cx: &mut Context<Self>) {
        if self.editing_cell(cx).is_some() && self.pending.is_none() && self.problem.is_none() {
            self.commit_and_move(step, window, cx);
        }
    }

    /// 不在编辑时按 Tab：交给根节点做焦点遍历，键盘用户才走得出去（小验证第九节）。
    fn on_grid_tab(&mut self, forward: bool, window: &mut Window, cx: &mut Context<Self>) {
        if self.editing_cell(cx).is_none() {
            cx.propagate();
            return;
        }
        let step = if forward { Step::Next } else { Step::Prev };
        self.commit_and_move(step, window, cx);
    }

    fn on_grid_undo(&mut self, cx: &mut Context<Self>) {
        if self.editing_cell(cx).is_none() {
            cx.emit(GridEvent::Undo);
        }
    }

    fn on_grid_redo(&mut self, cx: &mut Context<Self>) {
        if self.editing_cell(cx).is_none() {
            cx.emit(GridEvent::Redo);
        }
    }

    /// 确认这一格，再按 `step` 跳到下一格接着编辑。
    ///
    /// 文字没改：不惊动页面，直接走。改了：记下要往哪走，把 [`GridEvent::Commit`] 发给页面，停在编辑状态等它回话
    /// （[`Self::commit_accepted`] / [`Self::commit_rejected`]）——校验在服务层，组件自己不知道对不对。
    /// 事件排到这一轮效果处理的下一步才发（[`Self::deliver_commit`]），不在这一行里直接 `emit`。
    fn commit_and_move(&mut self, step: Step, window: &mut Window, cx: &mut Context<Self>) {
        let Some(cell @ (row, col)) = self.editing_cell(cx) else {
            // 没在编辑：换行集之后留下的、等不到回话的记录作废（页面问 pending() 时不该看到它）
            self.pending = None;
            return;
        };
        let text = self.editing_value(cx);
        let old = self.edit_text(row, col, cx).unwrap_or_default();
        if text == old {
            self.pending = None;
            self.problem = None;
            self.end_editing(cx);
            self.move_on(cell, step, window, cx);
            return;
        }
        // 已经交出去、文字也没再变：等页面回话，不重复发
        if self
            .pending
            .as_ref()
            .is_some_and(|pending| pending.cell == cell && pending.text == text)
        {
            return;
        }
        self.pending = Some(Pending {
            cell,
            text: text.clone(),
            step,
            delivered: false,
        });
        self.problem = None;
        // 为什么不在这里直接发：页面要求提交之后，可能在同一轮里、回话之前就换了行集（没等裁定就切月份）。
        // 直接发的话，事件的投递排在这一轮效果处理的前头，页面先拿到一个属于上一套行的 Commit，再按"现在的
        // 月份"去写，之后的回话也落在新行集上（跳进它的下一格、留下原因）。排到下一步再发，set_rows 就来得及
        // 先把这条记录作废，到时候什么都不发
        let grid = cx.weak_entity();
        cx.defer(move |cx| {
            if let Some(grid) = grid.upgrade() {
                grid.update(cx, |grid, cx| grid.deliver_commit(cx));
            }
        });
        cx.notify();
    }

    /// 把记下的那一格发给页面（[`Self::commit_and_move`] 排到效果处理里的那一步）。
    /// 记录已经作废（行集换了）、取消了、已经发过一次，或者已经不在编辑了：什么都不发。
    fn deliver_commit(&mut self, cx: &mut Context<Self>) {
        if self.editing_cell(cx).is_none() {
            // 不在编辑就没有可交的格（换行集、取消、进了别的格都会走到这里）：记录一并作废
            self.pending = None;
            return;
        }
        let Some(pending) = self.pending.as_mut() else {
            return;
        };
        if pending.delivered {
            return;
        }
        pending.delivered = true;
        let change = GridChange {
            row: pending.cell.0,
            col: pending.cell.1,
            text: pending.text.clone(),
        };
        cx.emit(GridEvent::Commit(vec![change]));
    }

    /// 编辑结束之后按 `step` 走：进下一格，或者（留在原地、到了头）结束。
    /// 只有"留在原地"这里不碰焦点——那是点到别处、页面要求先确认，焦点可能已经在别处、或者由页面处理；
    /// 其余到了头的情形（含被滚出视野）光标都在一个看不见的编辑框上，当场交回表格。
    /// "留在原地"之后光标要是还留在收掉的编辑框上，渲染时也会交回表格（[`Self::return_stranded_focus`]）。
    fn move_on(
        &mut self,
        from: (usize, usize),
        step: Step,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let next = match step {
            Step::Stay | Step::ScrolledAway => None,
            Step::Down => next_in_column(from, true, self.row_count(cx), |row, col| {
                self.cell_editable(row, col, cx)
            }),
            Step::Next | Step::Prev => {
                let forward = step == Step::Next;
                next_editable(
                    from,
                    forward,
                    self.column_count(cx),
                    self.row_count(cx),
                    |row, col| self.cell_editable(row, col, cx),
                )
            }
        };
        match next {
            Some((row, col)) => {
                self.begin_edit(row, col, window, cx);
            }
            // 最后一行最后一格之后（第一行第一格之前）：结束编辑，光标回表格
            None => {
                if step != Step::Stay {
                    self.focus_table(window, cx);
                }
                cx.notify();
            }
        }
    }

    /// 正在编辑的格被滚出视野：输入框元素不再画出来，按键就没有去处（小验证第三节 3.3：2026-12-22 无头测试
    /// 看到的——纵向滚到底部后按回车，值还在输入框里、但没有写进表格）。所以它一离开可见范围就提交，
    /// 不存在"看不见编辑框却还在编辑"的状态；半露的格编辑框还画得出来，不算。
    ///
    /// 表格记下的可见范围是上一次排版时算的，滚动要到下一次排版才在范围上体现。使用者自己滚动时不加干预、
    /// 保持原来的做法：表格通知的那一次范围可能还是旧的（编辑的格暂时还按旧范围算在视野里），要等范围更新
    /// 之后的下一次通知才判断得到——无头测试里只有"滚动之后紧挨着画帧"才收掉编辑，真实窗口里用滚轮滚走的
    /// 情形没有核实。可是组件自己跳进视野外的一格时（Tab、回车、页面的 `begin_edit`），`begin_edit` 刚请求
    /// 滚动、范围还没跟上，表格就通知了，这时按旧范围判断会把刚跳进来的格当成滚出视野、立刻把编辑收掉——
    /// 工资表 26 列、30 多行，1366 宽的窗口里行尾 Tab 回到最左边的列、回车到表格底下的下一行，都是这一种
    /// （WP23 的界面测试看到的）。所以跳进去的格在视野外时先竖起 [`Self::jumped`]，这里一见标记就不判断；
    /// 标记在排版之后由 [`EditableGrid::render`] 末尾的钩子放下，期间表格通知几次都挡得住。
    fn commit_if_scrolled_away(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some((row, col)) = self.editing_cell(cx) else {
            return;
        };
        if self.jumped {
            return;
        }
        if !self.cell_in_view(row, col, cx) {
            self.commit_on_leaving(Step::ScrolledAway, window, cx);
        }
    }

    /// 某一格按表格此刻记下的可见范围算不算在视野里。固定列永远在视野里；滚动列的范围是相对滚动区数的
    /// （两头各多留两列屏幕外的也画，所以"在范围里"比"在屏幕上"宽一点，和 [`Self::commit_if_scrolled_away`]
    /// 原来的口径一致）。
    fn cell_in_view(&self, row: usize, col: usize, cx: &App) -> bool {
        let fixed = self.fixed_column_count(cx);
        let range = self.table.read(cx).visible_range();
        range.rows().contains(&row) && (col < fixed || range.cols().contains(&(col - fixed)))
    }

    /// 合计行的滚动视口在排版之后把宽度报回来（[`totals_row`]）。返回宽度有没有变：变了要下一帧重画。
    pub(super) fn note_totals_viewport(&mut self, width: Pixels) -> bool {
        if self.totals_viewport == width {
            false
        } else {
            self.totals_viewport = width;
            true
        }
    }

    /// 画合计行要的表格几何，渲染时量好交给 [`totals_row`]（渲染中读不得自己这个实体）。
    fn totals_geometry(&self, cx: &App) -> TotalsGeometry {
        let column_count = self.column_count(cx);
        TotalsGeometry {
            prefix: self.prefix.clone(),
            fixed: self.fixed_column_count(cx),
            column_count,
            scrolled: self.horizontal_scroll(cx),
            max_scrolled: self.max_horizontal_scroll(cx),
            widths: (0..column_count)
                .map(|col| self.column_width(col, cx).unwrap_or(px(0.)))
                .collect(),
            rights: (0..column_count)
                .map(|col| {
                    self.column(col, cx)
                        .is_some_and(|column| column.align == GridAlign::Right)
                })
                .collect(),
            viewport: self.totals_viewport,
        }
    }

    fn end_editing(&mut self, cx: &mut Context<Self>) {
        // 编辑都结束了，"刚跳过去"的标记没有用处了：不留给下一格
        self.jumped = false;
        self.table.update(cx, |table, cx| {
            table.delegate_mut().editing = None;
            table.delegate_mut().editing_error = false;
            cx.notify();
        });
    }

    /// 编辑框收掉之后的光标（渲染时查）。引擎只在对话框里才自己找回焦点（组件库 `Root::restore_modal_focus`
    /// 只管弹出来的对话框），页面上的表格收掉编辑框之后，光标会留在一个已经不画的输入框上——方向键和 Ctrl+V
    /// 都没有去处。所以光标还停在编辑框上、而已经不在编辑了，就交回表格。
    ///
    /// 光标已经被别处拿走（点了拿得到焦点的控件、页面自己挪了、被清掉了——对话框关掉时会故意清掉、稍后还给它
    /// 的触发按钮）就不动；页面紧接着裁定（跳到了下一格，或者把这一格恢复了）时在编辑，也不动。
    /// 渲染中不能挪光标，排到这一轮效果处理的末尾再做，那时页面紧接着的裁定已经在状态里了。
    fn return_stranded_focus(&self, window: &Window, cx: &mut Context<Self>) {
        let on_editor = window
            .focused(cx)
            .is_some_and(|focused| focused == self.input.read(cx).focus_handle(cx));
        if !on_editor || self.editing_cell(cx).is_some() {
            return;
        }
        let grid = cx.entity();
        window.defer(cx, move |window, cx| {
            grid.update(cx, |grid, cx| {
                if grid.editing_cell(cx).is_none() {
                    grid.focus_table(window, cx);
                }
            });
        });
    }
}

impl Render for EditableGrid {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // 按键上下文设在这一层：它是 DataTable 的上级。编辑框里按 Tab，单行输入框自己不处理，
        // 按键传到这里被接住，排在外层根节点的焦点遍历之前（小验证第九节）。
        // 这一层同时是一期的 table_fit::host：表格靠它拿到高度，列宽跟着表格的实际宽度伸缩。
        let grid = cx.entity();
        self.return_stranded_focus(window, cx);
        let table = DataTable::new(&self.table)
            .bordered(false)
            .with_size(ROW_HEIGHT)
            .header_row_height(HEADER_ROW_HEIGHT);
        // 表格和合计行上下排在 host 里面，合计行才紧贴着表格。不能把它放在组件外面当兄弟元素：
        // 一期的 table_fit::host 会把容器底部不足一行的那一小段留成下内边距（表格按整行收口），
        // 合计行放在它后面就隔着一条 0 到一行高的空白带。合计行的高度正好是一行，所以放进来之后
        // host 算出的收口不变：表格照旧按整行收口，那一小段空落在合计行下面。
        let mut body = div()
            .size_full()
            .v_flex()
            .child(div().flex_1().min_h_0().child(table));
        if let Some(totals) = self.totals.clone() {
            body = body.child(totals_row(&grid, self.totals_geometry(cx), &totals, cx));
        }
        table_fit::host(&self.table, &grid)
            .key_context(GRID_CONTEXT)
            .on_action(
                cx.listener(|this, _: &GridTabNext, window, cx| this.on_grid_tab(true, window, cx)),
            )
            .on_action(
                cx.listener(|this, _: &GridTabPrev, window, cx| {
                    this.on_grid_tab(false, window, cx)
                }),
            )
            .on_action(cx.listener(|this, _: &GridPaste, _, cx| this.paste_from_clipboard(cx)))
            .on_action(cx.listener(|this, _: &GridUndo, _, cx| this.on_grid_undo(cx)))
            .on_action(cx.listener(|this, _: &GridRedo, _, cx| this.on_grid_redo(cx)))
            .child(body)
            // 排版之后的收尾：这一帧表格的可见范围已经跟着滚动更新了，"刚自己跳过去"的标记到这里才放得下。
            // 钩子是容器最后面的一个子元素，表格（和合计行）先排版；`window.on_next_frame` 在无头测试里
            // 不会被执行（测试的一帧直接调 `window.draw`，不走帧请求那一步），所以不靠它
            .on_prepaint({
                let grid = grid.downgrade();
                move |_, _, cx| {
                    if let Some(grid) = grid.upgrade() {
                        grid.update(cx, |grid, _| grid.jumped = false);
                    }
                }
            })
    }
}
