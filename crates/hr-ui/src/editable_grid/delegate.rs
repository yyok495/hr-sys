//! 可编辑表格的委托：列定义、斑马行、画格子；正在编辑的那一格画成输入框。
//!
//! 委托只管"画"。什么时候进入编辑、确认、取消在 [`super::EditableGrid`] 里；这一层通过它的弱引用把
//! Esc 和"鼠标在编辑框外面按下"交回去。两处做法是小验证踩出来的（`docs/phase2-dev/grid-spike.md` 第三节）：
//! 编辑框外面套一层按键上下文接 Esc、宿主层监听"外面按下"，原因写在 [`GridDelegate::render_editor`]。

use gpui_kit::component::input::{Input, InputState};
use gpui_kit::component::table::{Column, TableDelegate, TableState};
use gpui_kit::component::{ActiveTheme, Theme};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, Context, Div, Entity, InteractiveElement, IntoElement, ParentElement,
    SharedString, Stateful, Styled, WeakEntity, Window, div, px,
};

use crate::grid::zebra_row;
use crate::metrics::ROW_HEIGHT;
use crate::table_fit::{self, ColumnWidths, FitsColumns, MIN_COLUMN_WIDTH};

use super::{
    CELL_EDITOR_CONTEXT, CellLook, CellPaint, EditableGrid, GridAlign, GridCell, GridColumn,
    GridEscape, GridRow, PaintCell, cell_input_id,
};

/// 可编辑表格的委托。
pub(super) struct GridDelegate {
    pub(super) columns: Vec<GridColumn>,
    pub(super) rows: Vec<GridRow>,
    /// 正在编辑的 (行, 列)。
    pub(super) editing: Option<(usize, usize)>,
    /// 编辑中的格被页面拦下过（编辑框描红）。
    pub(super) editing_error: bool,
    /// 单元格编辑框的状态；同一时刻只画在正在编辑的那一格里。
    pub(super) input: Entity<InputState>,
    /// 组件的弱引用：编辑框外面那一层收到 Esc、鼠标在外面按下时通知它。
    pub(super) grid: WeakEntity<EditableGrid>,
    /// 各列宽度，跟着表格的实际宽度伸缩（一期的 `table_fit::ColumnWidths`）。
    pub(super) widths: ColumnWidths,
    /// 页面替某些格自己画内容的回调（开关、带图标的名字）；没有就都按默认画法画。
    pub(super) painter: Option<PaintCell>,
    /// 元素编号的前缀。
    pub(super) prefix: String,
}

impl GridDelegate {
    pub(super) fn new(
        columns: Vec<GridColumn>,
        prefix: String,
        input: Entity<InputState>,
        grid: WeakEntity<EditableGrid>,
    ) -> Self {
        let widths = ColumnWidths::new(columns.iter().map(|column| px(column.base)));
        Self {
            columns,
            rows: Vec::new(),
            editing: None,
            editing_error: false,
            input,
            grid,
            widths,
            painter: None,
            prefix,
        }
    }

    /// 正在编辑的那一格：输入框外面套一层带按键上下文的容器。
    ///
    /// 组件库的 `DataTable` 自己把 Esc 绑成"清选择"，而它在编辑框的外面：Esc 从输入框一路往外传，
    /// 先到表格、把这一格的选中清掉，页面在外面那层容器上再怎么绑都排在它后面。所以这里在表格的
    /// 里面、输入框的外面再套一层，Esc 在这一层就被接住，交给组件取消编辑
    /// （小验证第三节 3.1：分册写的"在表格的按键上下文里绑"行不通）。
    ///
    /// 这一层还监听"鼠标在它外面按下"。只读列声明成了不可选中，点它组件库什么事件都不发——保存不能指望
    /// "点了别的格"或者失焦来触发（小验证第三节 3.2）。鼠标在编辑框外面按下的那一刻就提交，点哪里都一样
    /// （`EditableGrid::click_outside_editor`）。点编辑框自己不触发。
    fn render_editor(&self, row_ix: usize, col_ix: usize, theme: &Theme) -> AnyElement {
        let escape = self.grid.clone();
        let outside = self.grid.clone();
        // 格子上下各有 4px 内边距，编辑框填满剩下的高度
        let input = Styled::w_full(Styled::h(
            Input::new(&self.input).id(cell_input_id(&self.prefix, row_ix, col_ix)),
            ROW_HEIGHT - px(8.),
        ));
        // 被页面拦下的编辑框拿到光标时也保持红框（同一期 support::text_input 的做法）
        let input = if self.editing_error {
            Styled::border_color(Input::focus_bordered(input, false), theme.danger)
        } else {
            input
        };
        div()
            .key_context(CELL_EDITOR_CONTEXT)
            .size_full()
            .on_action(move |_: &GridEscape, window, cx| {
                if let Some(grid) = escape.upgrade() {
                    grid.update(cx, |grid, cx| grid.cancel_edit(window, cx));
                }
            })
            .on_mouse_down_out(move |_, window, cx| {
                if let Some(grid) = outside.upgrade() {
                    grid.update(cx, |grid, cx| grid.click_outside_editor(window, cx));
                }
            })
            .child(input)
            .into_any_element()
    }

    /// 没在编辑的格按默认画法画：文字（空值显示次要色的"—"）、颜色、字体。
    fn render_cell(&self, row_ix: usize, col_ix: usize, theme: &Theme) -> AnyElement {
        let Some(cell) = self.cell(row_ix, col_ix) else {
            return div().size_full().into_any_element();
        };
        let column = &self.columns[col_ix];
        let dimmed = self.rows[row_ix].dimmed;
        // 元素要活过这次绘制，文字得自己拿一份
        let text = cell.display.clone();
        let empty = text.is_empty();
        div()
            .size_full()
            // 只读的公式列、档案列铺浅灰底；可编辑的列是表格自己的白底
            .when(column.shaded, |cell| cell.bg(theme.muted))
            .when(empty, |cell| {
                cell.child("—").text_color(theme.muted_foreground)
            })
            .when(!empty, |cell| cell.child(text))
            .when(!empty && (dimmed || cell.look == CellLook::Muted), |cell| {
                cell.text_color(theme.muted_foreground)
            })
            // 红字（实发为负、错误）比"整行变灰"优先
            .when(!empty && cell.look == CellLook::Danger, |cell| {
                cell.text_color(theme.danger)
            })
            .when(
                !empty && (column.mono || cell.look == CellLook::Mono),
                |cell| cell.font_family(theme.mono_font_family.clone()),
            )
            .into_any_element()
    }

    fn cell(&self, row_ix: usize, col_ix: usize) -> Option<&GridCell> {
        self.rows.get(row_ix)?.cells.get(col_ix)
    }
}

impl FitsColumns for GridDelegate {
    fn column_widths(&mut self) -> &mut ColumnWidths {
        &mut self.widths
    }
}

impl TableDelegate for GridDelegate {
    fn columns_count(&self, _cx: &App) -> usize {
        self.columns.len()
    }

    fn rows_count(&self, _cx: &App) -> usize {
        self.rows.len()
    }

    fn column(&self, col_ix: usize, _cx: &App) -> Column {
        let spec = &self.columns[col_ix];
        Column::new(spec.key.clone(), spec.title.clone())
            .resizable(true)
            .movable(false)
            .width(self.widths.get(col_ix))
            .min_width(px(MIN_COLUMN_WIDTH))
            .when(spec.align == GridAlign::Right, |column| column.text_right())
            .when(spec.fixed, |column| column.fixed_left())
            // 只读列默认不参与选择：选不中、双击不发事件，方向键跳格自动跳过。
            // 页面点名可选的例外（社保的五格计算列）照常能点选——覆盖录入的入口要先选中那一格
            .when(!(spec.editable || spec.selectable), |column| {
                column.selectable(false)
            })
    }

    // 斑马纹只画在数据行上（组件库的 stripe 会在最后一行下面接着画空的斑马行）
    fn render_tr(
        &mut self,
        row_ix: usize,
        _window: &mut Window,
        cx: &mut Context<TableState<Self>>,
    ) -> Stateful<Div> {
        zebra_row(row_ix, cx)
    }

    // 各列铺满表格之后，末尾不再留组件库默认的空隙
    fn render_last_empty_col(
        &mut self,
        _window: &mut Window,
        _cx: &mut Context<TableState<Self>>,
    ) -> impl IntoElement {
        table_fit::trailing_column()
    }

    fn render_td(
        &mut self,
        row_ix: usize,
        col_ix: usize,
        _window: &mut Window,
        cx: &mut Context<TableState<Self>>,
    ) -> impl IntoElement {
        let theme = cx.theme().clone();
        if self.editing == Some((row_ix, col_ix)) {
            return self.render_editor(row_ix, col_ix, &theme);
        }
        // 页面要自己画的格（开关、带图标的名字）：问一次页面
        if let Some(painted) = self.painter.as_ref().and_then(|paint| {
            paint(&CellPaint {
                row: row_ix,
                col: col_ix,
                cell: self.cell(row_ix, col_ix)?,
                dimmed: self.rows.get(row_ix).is_some_and(|row| row.dimmed),
                theme: &theme,
            })
        }) {
            return painted;
        }
        self.render_cell(row_ix, col_ix, &theme)
    }

    /// 读屏软件读这一格的内容（组件库只把这里返回的文字交给读屏）。
    fn cell_label(&self, row_ix: usize, col_ix: usize, _cx: &App) -> Option<SharedString> {
        self.cell(row_ix, col_ix)
            .map(|cell| cell.display.clone().into())
    }
}
