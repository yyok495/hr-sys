//! 名册页"选择要显示的列"的对话框内容：每一列一行，勾上的显示并导出，右边的按钮调整先后。
//!
//! 只是编辑一份临时的顺序和勾选；点对话框的确认按钮才由名册页存成"我的视图"。

use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::{ActiveTheme, Disableable, StyledExt};
use gpui_kit::{
    Context, InteractiveElement, IntoElement, ParentElement, Render, Styled, TestSupportExt,
    Window, div, px,
};

use hr_domain::roster::RosterColumn;

use crate::metrics::{CONTROL_HEIGHT, inline_button};
use crate::support;

/// 选列对话框内容。
pub struct ColumnsForm {
    /// 名册的全部列，顺序和名册一致。
    columns: Vec<RosterColumn>,
    /// 各行显示的是哪一列（在 `columns` 里的下标），按现在的显示顺序。
    order: Vec<usize>,
    /// 各列是否显示，下标同 `columns`。
    visible: Vec<bool>,
}

/// 列清单最多这么高，再多就在对话框里滚动。
const LIST_HEIGHT: gpui_kit::Pixels = px(420.);

impl ColumnsForm {
    /// `shown_keys` 是现在显示的列的键，按显示顺序；没保存过视图时给全部列。
    pub fn new(columns: &[RosterColumn], shown_keys: &[String]) -> Self {
        let mut visible = vec![false; columns.len()];
        let mut order: Vec<usize> = Vec::new();
        for key in shown_keys {
            if let Some(ix) = columns.iter().position(|column| column.key == key)
                && !order.contains(&ix)
            {
                visible[ix] = true;
                order.push(ix);
            }
        }
        // 没显示的列排在后面，方便再把它们勾回来
        for ix in 0..columns.len() {
            if !order.contains(&ix) {
                order.push(ix);
            }
        }
        Self {
            columns: columns.to_vec(),
            order,
            visible,
        }
    }

    /// 勾上的列的键，按显示顺序（界面测试和保存时用）。
    pub fn shown_keys(&self) -> Vec<String> {
        self.order
            .iter()
            .filter(|ix| self.visible[**ix])
            .map(|ix| self.columns[*ix].key.to_string())
            .collect()
    }

    /// 勾上或取消勾选一列。
    pub fn toggle(&mut self, key: &str, cx: &mut Context<Self>) {
        if let Some(ix) = self.index(key) {
            self.visible[ix] = !self.visible[ix];
            cx.notify();
        }
    }

    /// 把一列往上或往下挪一位（界面测试用）；已经在最边上时什么都不动。
    pub fn move_column(&mut self, key: &str, earlier: bool, cx: &mut Context<Self>) {
        let Some(ix) = self.index(key) else {
            return;
        };
        let position = self.order.iter().position(|found| *found == ix);
        let swap_with = position.and_then(|position| {
            if earlier {
                position.checked_sub(1)
            } else if position + 1 < self.order.len() {
                Some(position + 1)
            } else {
                None
            }
        });
        if let (Some(position), Some(swap_with)) = (position, swap_with)
            && position != swap_with
        {
            self.order.swap(position, swap_with);
            cx.notify();
        }
    }

    /// 全部勾上（顺序不变）。
    pub fn show_all(&mut self, cx: &mut Context<Self>) {
        self.visible.iter_mut().for_each(|shown| *shown = true);
        cx.notify();
    }

    fn index(&self, key: &str) -> Option<usize> {
        self.columns.iter().position(|column| column.key == key)
    }
}

impl Render for ColumnsForm {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let muted = cx.theme().muted_foreground;
        let rows: Vec<_> = self
            .order
            .iter()
            .enumerate()
            .map(|(position, ix)| {
                let column = &self.columns[*ix];
                let key = column.key;
                let shown = self.visible[*ix];
                // 行在滚动容器里，禁止收缩，否则列一多就被压扁裁掉
                div()
                    .id(format!("column-row-{key}"))
                    .test_support()
                    .flex_shrink_0()
                    .h_flex()
                    .items_center()
                    .gap_2()
                    .py_1()
                    .child(
                        Checkbox::new(format!("column-visible-{key}"))
                            .label(support::roster_label(&self.columns, *ix))
                            .checked(shown)
                            .on_click(cx.listener(move |this, _, _, cx| this.toggle(key, cx))),
                    )
                    .child(div().flex_1())
                    .child(
                        inline_button(format!("column-up-{key}"))
                            .label("上移")
                            .disabled(position == 0)
                            .on_click(
                                cx.listener(move |this, _, _, cx| this.move_column(key, true, cx)),
                            ),
                    )
                    .child(
                        inline_button(format!("column-down-{key}"))
                            .label("下移")
                            .disabled(position + 1 == self.order.len())
                            .on_click(
                                cx.listener(move |this, _, _, cx| this.move_column(key, false, cx)),
                            ),
                    )
            })
            .collect();
        let shown = self.shown_keys().len();
        div()
            .id("columns-form")
            .test_support()
            .v_flex()
            .p_4()
            .gap_3()
            .child(
                div()
                    .h_flex()
                    .items_center()
                    .gap_3()
                    .text_sm()
                    .child(format!(
                        "共 {} 列，已勾上 {shown} 列。勾上的显示在名册里并导出，用右边的按钮调整先后。",
                        self.columns.len()
                    ))
                    .child(
                        inline_button("columns-show-all")
                            .label("全部显示")
                            .h(CONTROL_HEIGHT)
                            .on_click(cx.listener(|this, _, _, cx| this.show_all(cx))),
                    ),
            )
            .child(
                div()
                    .id("columns-list")
                    .test_support()
                    .child(
                        div()
                            .max_h(LIST_HEIGHT)
                            .v_flex()
                            .children(rows)
                            // 带滚动条的滚动容器（普通 overflow_y_scroll 不画滚动条）
                            .overflow_y_scrollbar(),
                    ),
            )
            .child(div().text_xs().text_color(muted).child(
                "拖动名册表头之间的边界可以调列宽，调过的宽度也会记住。",
            ))
    }
}
