//! 通用列表表格：给一组列和一组行就能画出一张表，列宽跟着表格的实际宽度伸缩。
//!
//! 列表类页面（组织与岗位、到期提醒、操作日志、备份列表、导入预览……）都用它，
//! 不必每页各写一遍表格委托。表头点击排序这里不做，行按页面给的顺序显示；
//! 需要点击表头排序的表格（员工列表、数据字典）仍用自己的委托。

use std::borrow::Cow;

use gpui_kit::component::table::{Column, DataTable, TableDelegate, TableState};
use gpui_kit::component::tag::Tag;
use gpui_kit::component::{ActiveTheme, Sizable, StyledExt};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    App, AppContext, Context, Div, Entity, IntoElement, ParentElement, Stateful, Styled, Window,
    div, px,
};

use crate::metrics::{HEADER_ROW_HEIGHT, ROW_HEIGHT};
use crate::table_fit::{self, ColumnWidths, FitsColumns, MIN_COLUMN_WIDTH};

/// 一列的对齐方式。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Align {
    Left,
    Right,
}

/// 一列的定义：键、标题、基准宽度（也是最窄宽度）、对齐。
///
/// 标题多半是固定文字；名册的列标题按系统参数生成，所以也允许是运行时拼出来的。
#[derive(Debug, Clone, PartialEq)]
pub struct GridColumn {
    pub key: &'static str,
    pub title: Cow<'static, str>,
    pub base: f32,
    pub align: Align,
}

impl GridColumn {
    /// 左对齐的一列。
    pub const fn new(key: &'static str, title: &'static str, base: f32) -> Self {
        Self {
            key,
            title: Cow::Borrowed(title),
            base,
            align: Align::Left,
        }
    }

    /// 右对齐的一列（数字、日期）。
    pub const fn right(key: &'static str, title: &'static str, base: f32) -> Self {
        Self {
            key,
            title: Cow::Borrowed(title),
            base,
            align: Align::Right,
        }
    }

    /// 标题在运行时才知道的一列（名册的列）。
    pub fn titled(key: &'static str, title: String, base: f32, align: Align) -> Self {
        Self {
            key,
            title: Cow::Owned(title),
            base,
            align,
        }
    }
}

/// 单元格里标签的颜色。语义按规范约定：绿 = 成功，橙 = 提醒，红 = 错误与不可逆。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TagKind {
    Neutral,
    Success,
    Warning,
    Danger,
    Info,
}

/// 一格里显示的内容。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GridCell {
    Text(String),
    /// 右对齐的数字（列本身要设成右对齐）。
    Number(String),
    /// 次要色的文字：备注、补充说明。
    Muted(String),
    /// 红色的文字：错误原因（导入预览里有问题的行）。
    Problem(String),
    /// 等宽字体：编码、工号。
    Mono(String),
    Tag(TagKind, String),
    /// 没有内容，显示成"—"。
    Empty,
}

impl GridCell {
    pub fn text(text: impl Into<String>) -> Self {
        let text: String = text.into();
        if text.is_empty() {
            GridCell::Empty
        } else {
            GridCell::Text(text)
        }
    }

    pub fn number(number: impl std::fmt::Display) -> Self {
        GridCell::Number(number.to_string())
    }
}

/// 一行。
pub type GridRow = Vec<GridCell>;

/// 一张通用表格的数据：列定义和行。
pub struct GridTable {
    columns: Vec<GridColumn>,
    rows: Vec<GridRow>,
    /// 各列宽度，跟着表格的实际宽度伸缩。
    widths: ColumnWidths,
}

impl GridTable {
    /// 只有列定义、还没有行的表。
    pub fn new(columns: Vec<GridColumn>) -> Self {
        let widths = ColumnWidths::new(columns.iter().map(|column| px(column.base)));
        Self {
            columns,
            rows: Vec::new(),
            widths,
        }
    }

    /// 换掉全部的行。每行的格数要和列数一致。
    pub fn set_rows(&mut self, rows: Vec<GridRow>) {
        debug_assert!(
            rows.iter().all(|row| row.len() == self.columns.len()),
            "每一行的格数要和列数一致"
        );
        self.rows = rows;
    }

    /// 各列此刻的基准宽度（最窄宽度），顺序与列一致。使用者拖过列边界之后它跟着变，
    /// 名册页拿它记住"我的视图"里每一列的宽度。
    pub fn base_widths(&self) -> Vec<f32> {
        self.widths.base_widths().to_vec()
    }
}

impl FitsColumns for GridTable {
    fn column_widths(&mut self) -> &mut ColumnWidths {
        &mut self.widths
    }
}

impl TableDelegate for GridTable {
    fn columns_count(&self, _: &App) -> usize {
        self.columns.len()
    }

    fn rows_count(&self, _: &App) -> usize {
        self.rows.len()
    }

    fn column(&self, col_ix: usize, _: &App) -> Column {
        let column = &self.columns[col_ix];
        Column::new(column.key, column.title.as_ref())
            .resizable(true)
            .movable(false)
            .width(self.widths.get(col_ix))
            .min_width(px(MIN_COLUMN_WIDTH))
            .when(column.align == Align::Right, |column| column.text_right())
    }

    // 各列铺满表格之后，末尾不再留组件库默认的空隙
    fn render_last_empty_col(
        &mut self,
        _: &mut Window,
        _: &mut Context<TableState<Self>>,
    ) -> impl IntoElement {
        table_fit::trailing_column()
    }

    fn render_td(
        &mut self,
        row_ix: usize,
        col_ix: usize,
        _: &mut Window,
        cx: &mut Context<TableState<Self>>,
    ) -> impl IntoElement {
        let theme = cx.theme().clone();
        let cell = self.rows.get(row_ix).and_then(|row| row.get(col_ix));
        let plain = |text: String| div().child(text);
        match cell {
            Some(GridCell::Text(text)) => plain(text.clone()),
            Some(GridCell::Number(text)) => plain(text.clone()),
            Some(GridCell::Muted(text)) => plain(text.clone()).text_color(theme.muted_foreground),
            Some(GridCell::Problem(text)) => plain(text.clone()).text_color(theme.danger),
            Some(GridCell::Mono(text)) => {
                plain(text.clone()).font_family(theme.mono_font_family.clone())
            }
            Some(GridCell::Tag(kind, text)) => {
                // 标签外面套一层横向布局才保持自身宽度：直接放进单元格会被拉伸成整格宽
                let tag = match kind {
                    TagKind::Neutral => Tag::secondary(),
                    TagKind::Success => Tag::success(),
                    TagKind::Warning => Tag::warning(),
                    TagKind::Danger => Tag::danger(),
                    TagKind::Info => Tag::info(),
                };
                div().h_flex().child(tag.child(text.clone()))
            }
            // 没有内容或越界都显示成"—"
            Some(GridCell::Empty) | None => {
                plain("—".to_string()).text_color(theme.muted_foreground)
            }
        }
    }
}

/// 建一张表：`selectable` 为真时可以单击选中一行。
pub fn new_table(
    columns: Vec<GridColumn>,
    selectable: bool,
    window: &mut Window,
    cx: &mut App,
) -> Entity<TableState<GridTable>> {
    cx.new(|cx| {
        TableState::new(GridTable::new(columns), window, cx)
            .row_selectable(selectable)
            .cell_selectable(false)
            .col_selectable(false)
    })
}

/// 把表摆进卡片：外面这一层在排版后拿到表格的实际宽度，列宽跟着伸缩。
pub fn host<P: 'static>(table: &Entity<TableState<GridTable>>, page: &Entity<P>) -> Stateful<Div> {
    table_fit::host(table, page).child(
        DataTable::new(table)
            .stripe(true)
            .bordered(false)
            .with_size(ROW_HEIGHT)
            .header_row_height(HEADER_ROW_HEIGHT),
    )
}

/// 换掉表里的行并重画。
pub fn show_rows(table: &Entity<TableState<GridTable>>, rows: Vec<GridRow>, cx: &mut App) {
    table.update(cx, |table, cx| {
        table.delegate_mut().set_rows(rows);
        table.refresh(cx);
    });
}
