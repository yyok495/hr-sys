//! 工资项目维护（WP32；界面分册 2.4.4）：工资规则页面最下面那张"工资项目"卡片——全部项目的清单（含停用的），
//! 以及"新增工资项目 / 修改工资项目"的表单（对话框由页面经 `support::form_dialog` 打开）。
//!
//! 清单、选中的行、开着的表单这些状态在 [`ItemsSection`]，它挂在 [`PayRulesPage`] 的 `items` 一栏上；
//! 这里给页面加的方法都在 `impl PayRulesPage` 里，卡片由 [`PayRulesPage::render_items_card`] 画，
//! 工资规则页面的 `view` 在接力位上返回它。
//!
//! 这里只做采集和显示，规矩有四条：
//!
//! - **编码不让使用者填。**表单里没有编码一栏：新增时交上去的 `code` 留空，由服务层起一个（总纲 3.6、8.4 第 21 条）；
//!   它是列设置、日志、快照里认这一项用的键，界面上也不显示。
//! - **合不合法由服务层说。**名称没填、公式槽被别的启用项目占着……文字都是服务层的原话，界面只把它画到对应的那一栏
//!   下面、输入框描红、光标放过去；界面自己写的只有"没填"这一种（下拉停在"请选择"上、顺序不是整数、导出列不是列字母），
//!   同一期参数行的写法。
//! - **预置且程序依赖的项目**（`builtin`）：种类、数值来源、公式三栏画成只读，其余都能改（总纲 3.1.1）。服务层对这三样
//!   一律沿用库里的，这里交上去的也就是库里现在的值。自定义项目的这三栏是下拉，选了"按公式算"才有公式可选。
//! - **"这一项照发不计税"只是一句提醒。**发放项既不计入应发、计税属性又是"与计税无关"时，它在实发里照发、却不进
//!   应税收入（总纲 3.4 的说明、8.8）；表单里给一句橙色提醒，不拦保存。

use std::sync::Arc;

use gpui_kit::component::ActiveTheme as _;
use gpui_kit::component::Disableable as _;
use gpui_kit::component::StyledExt as _;
use gpui_kit::component::WindowExt as _;
use gpui_kit::component::alert::Alert;
use gpui_kit::component::button::ButtonVariants as _;
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::form::{Field, Form, field};
use gpui_kit::component::input::{InputEvent, InputState, Textarea, TextareaState};
use gpui_kit::component::select::SelectEvent;
use gpui_kit::component::table::{TableEvent, TableState};
use gpui_kit::{
    AnyElement, App, AppContext, Context, Entity, InteractiveElement, IntoElement, ParentElement,
    Render, SharedString, StatefulInteractiveElement as _, Styled, TestSupportExt, Window, div, px,
};

use hr_app::AppError;
use hr_app::HrService;
use hr_app::pay::rules::{FIELD_FORMULA, FIELD_KIND, FIELD_NAME};
use hr_domain::Issues;
use hr_domain::model::ItemStatus;
use hr_domain::model::codes;
use hr_domain::pay_model::{
    PayFormula, PayItem, PayItemId, PayItemKind, PaySource, Rounding, TaxAttribute,
};

use crate::grid::{self, GridCell, GridColumn, TagKind};
use crate::metrics::{self, standard_button};
use crate::support::{self, Choice};
use crate::table_fit;
use crate::widgets;

use super::rules::PayRulesPage;

// ---------- 元素编号（界面分册 0.2：工资项目用 item- 前缀） ----------

/// "工资项目"卡片。
const CARD_ID: &str = "item-card";
/// 卡片标题里的汇总"共 N 项"。
const SUMMARY_ID: &str = "item-summary";
/// 「新增项目…」。
const ADD_ID: &str = "item-add";
/// 清单表的容器（组件库把表格根节点的编号写死成 `table`，同屏多表和界面测试都靠这一层区分）。
const TABLE_ID: &str = "item-table";
/// 「停用」/「启用」。
const TOGGLE_ID: &str = "item-toggle";
/// 「修改…」。
const EDIT_ID: &str = "item-edit";
/// 停用 / 启用被服务层拒绝时画在卡片里的那一条（外层容器，登记编号）。
const REFUSAL_ID: &str = "item-refusal";
/// 上面那一条提示条自己的编号：组件库的提示条不登记编号，登记的是外层。
const REFUSAL_INNER_ID: &str = "item-refusal-inner";
/// 新增 / 修改项目的对话框内容。
const FORM_ID: &str = "item-form";
/// 不属于某一栏的问题（服务层一般性的拒绝）。
const FORM_PROBLEM_ID: &str = "item-form-problem";
/// 对话框的确认键「保存」。
const SAVE_ID: &str = "item-save";
/// 名称一栏。
const NAME_ID: &str = "item-name";
/// 顺序一栏。
const SORT_ID: &str = "item-sort";
/// 类别一栏。
const KIND_ID: &str = "item-kind";
/// 数值来源一栏。
const SOURCE_ID: &str = "item-source";
/// 公式一栏。
const FORMULA_ID: &str = "item-formula";
/// 勾选框"计入应发工资"。
const IN_GROSS_ID: &str = "item-in-gross";
/// 勾选框"计入社保公积金合计"。
const IN_SOCIAL_ID: &str = "item-in-social";
/// 勾选框"计入工会经费基数"。
const IN_UNION_ID: &str = "item-in-union";
/// 计税属性一栏。
const TAX_ID: &str = "item-tax-attribute";
/// 取整方式一栏。
const ROUNDING_ID: &str = "item-rounding";
/// 导出列一栏。
const EXPORT_ID: &str = "item-export-column";
/// 说明一栏。
const NOTE_ID: &str = "item-note";

/// 领域层 `check_item_attrs` 报"扣款项不能同时勾两处"时用的字段名（它写在那个函数里，没有常量）：
/// 提示画在"计入社保公积金合计"那一组勾选框的下面。
const FIELD_IN_SOCIAL_TOTAL: &str = "in_social_total";

// ---------- 文字、尺寸 ----------

/// 下拉还没有选时停在那一项上的文字。
const NOT_CHOSEN: &str = "请选择";
/// 没有内容时显示的记号。
const DASH: &str = "—";
/// 卡片在滚动列表里的高度：定了高，里面的表才有高度（界面分册 2.4.4）。
const CARD_HEIGHT: f32 = 480.;
/// 新增 / 修改项目的对话框的宽度（界面分册 2.4.4）。
const DIALOG_WIDTH: f32 = 760.;
/// 说明那一栏（多行输入框）的高度，同一期各对话框的说明栏。
const NOTE_AREA_HEIGHT: f32 = 76.;
/// 预置项目只读的那两栏（类别、数值来源）下面的说明。
const LOCKED_NOTE: &str = "预置的项目，这一项不能改";
/// 预置项目的公式那一栏下面的说明：顺便交代哪些能改（总纲 3.1.1）。
const LOCKED_FORMULA_NOTE: &str =
    "预置的项目，公式不能改；名称、顺序、计入哪些合计、计税属性、取整方式、导出列、说明都可以改";
/// 自定义项目的数值来源不是"按公式算"时，公式那一栏的说明。
const NO_FORMULA_NOTE: &str = "只有数值来源是「按公式算」的项目才有公式";
/// 自定义项目选公式时的说明。
const FORMULA_NOTE: &str =
    "公式槽各有固定的算法，预置的项目各占一个；同一个公式只能有一个启用的项目";
/// 顺序那一栏的说明。
const SORT_NOTE: &str = "0 或正整数，数字小的排在前面";
/// 导出列那一栏的说明（界面分册 2.4.4）。
const EXPORT_NOTE: &str = "对应现行表的列字母（如 K），留空不导出；两个项目可以对应同一列";
/// 顺序空着时的说明。
const SORT_BLANK: &str = "请填写顺序：0 或正整数，数字小的排在前面";
/// "这一项照发不计税"的提醒（总纲 3.4 的说明；不拦保存）。
const UNTAXED_HINT: &str = "这一项照发不计税：不计入应发工资、计税属性又是“与计税无关”，它会进实发工资、不进应税收入。\
     要它计税，请把计税属性改成“计入应税收入”；要它进应发工资，请勾上“计入应发工资”。";
/// 名称输入框的占位文字。
const NAME_PLACEHOLDER: &str = "工资表上这一列的列名，如：交通补贴";
/// 顺序输入框的占位文字。
const SORT_PLACEHOLDER: &str = "如：25";
/// 导出列输入框的占位文字。
const EXPORT_PLACEHOLDER: &str = "如 K，留空不导出";
/// 说明的占位文字。
const NOTE_PLACEHOLDER: &str = "可不填，例如依据哪份文件";

// ---------------------------------------------------------------------------
// 清单表
// ---------------------------------------------------------------------------

/// 清单表的各列：键、标题、基准宽度（也是最窄宽度）。十二列合计 1430px，比卡片宽，表自己横向滚动
/// （界面分册 2.4.4）。
fn item_columns() -> Vec<GridColumn> {
    vec![
        GridColumn::right("sort_order", "顺序", 60.),
        GridColumn::new("name", "名称", 170.),
        GridColumn::new("kind", "类别", 100.),
        GridColumn::new("source", "数值来源", 110.),
        GridColumn::new("formula", "公式", 150.),
        GridColumn::new("in_gross", "计入应发", 90.),
        GridColumn::new("in_social_total", "计入社保合计", 120.),
        GridColumn::new("tax_attribute", "计税属性", 170.),
        GridColumn::new("in_union_base", "计工会经费基数", 130.),
        GridColumn::new("rounding", "取整方式", 150.),
        GridColumn::new("export_column", "导出列", 90.),
        GridColumn::new("status", "状态", 90.),
    ]
}

/// 一个项目在清单里的一行。
fn item_row(item: &PayItem, kinds: &[(String, String, bool)]) -> Vec<GridCell> {
    // 勾了的写"是"，没勾的是次要色的"—"：一期的通用表格单元格里放不了图标
    let check = |on: bool| {
        if on {
            GridCell::text("是")
        } else {
            GridCell::Empty
        }
    };
    let status = if item.status == ItemStatus::Active {
        TagKind::Success
    } else {
        TagKind::Neutral
    };
    vec![
        GridCell::Number(item.sort_order.to_string()),
        GridCell::text(item.name.clone()),
        GridCell::text(kind_name(item.kind, kinds)),
        GridCell::text(item.source.label()),
        item.formula
            .map_or(GridCell::Empty, |formula| GridCell::text(formula.label())),
        check(item.in_gross),
        check(item.in_social_total),
        GridCell::text(item.tax_attribute.label()),
        check(item.in_union_base),
        GridCell::text(item.rounding.label()),
        if item.export_column.is_empty() {
            GridCell::Empty
        } else {
            GridCell::Mono(item.export_column.clone())
        },
        GridCell::Tag(status, item.status.label().to_string()),
    ]
}

/// 类别的名称：取字典「工资项目类别」里同一编码的名称；字典里没有的按枚举自己的叫法。
fn kind_name(kind: PayItemKind, kinds: &[(String, String, bool)]) -> String {
    kinds
        .iter()
        .find(|(code, _, _)| code == kind.as_str())
        .map_or_else(|| kind.label().to_string(), |(_, name, _)| name.clone())
}

// ---------------------------------------------------------------------------
// 卡片的状态
// ---------------------------------------------------------------------------

/// "工资项目"卡片的状态：清单表、全部项目、选中的行、开着的表单、停用被拒时的话。
pub(super) struct ItemsSection {
    /// 服务层句柄：取数、停用 / 启用都经它。
    service: Arc<HrService>,
    /// 清单表。
    table: Entity<TableState<grid::GridTable>>,
    /// 全部项目（含停用的），按显示顺序，和表里的行一一对应。
    items: Vec<PayItem>,
    /// 字典「工资项目类别」的取值：编码、名称、是否启用。"类别"一列和表单的下拉用。
    kinds: Vec<(String, String, bool)>,
    /// 表里选中的那一行。
    selected: Option<usize>,
    /// 此刻打开着的"新增 / 修改工资项目"表单。对话框按 Esc、点取消关掉时这里不会自动清掉（`support::form_dialog`
    /// 没有关闭的回调，同一期各表单一样），保存成功才清；再打开会换上新的。
    form: Option<Entity<ItemForm>>,
    /// 停用 / 启用被服务层拒绝时的话：画在卡片里操作按钮的下面，换选一行或点掉它才消失。
    refusal: Option<String>,
    /// 下一次重新取数之后要选中并滚动到的那一项：刚保存过的（新增的项目多半排在最后，不滚到它就看不见）。
    reveal: Option<PayItemId>,
}

impl ItemsSection {
    /// 建卡片的状态和清单表，订阅表的行选中、列宽拖动。
    pub(super) fn new(
        service: Arc<HrService>,
        window: &mut Window,
        cx: &mut Context<PayRulesPage>,
    ) -> Self {
        let table = grid::new_table(item_columns(), true, window, cx);
        // 单击一行 → 记住选中的行（"停用""修改…"据它启用）；拖完列边界 → 记住新的宽度
        cx.subscribe_in(&table, window, |this, _, event: &TableEvent, _, cx| {
            this.item_table_event(event, cx)
        })
        .detach();
        Self {
            service,
            table,
            items: Vec::new(),
            kinds: Vec::new(),
            selected: None,
            form: None,
            refusal: None,
            reveal: None,
        }
    }

    /// 重新取数：全部项目和类别的字典。原来选着的（按编号找）还选着；刚保存过的那一项选中并滚动到它。
    /// 取不到时什么都不改，把原因交回去，由页面当作整页取数失败显示。
    pub(super) fn load(&mut self, cx: &mut Context<PayRulesPage>) -> Result<(), String> {
        let items = self
            .service
            .pay_items()
            .map_err(|error| error.to_string())?;
        // 类别的名称取字典；读不到就按枚举自己的叫法显示，保存时合不合法由服务层说
        let kinds = self
            .service
            .dictionary_items(codes::dict::PAY_ITEM_CATEGORY)
            .map(|items| support::listed(items, |item| (item.code, item.name, item.enabled)))
            .unwrap_or_default();
        let reveal = self.reveal.take();
        let keep = reveal.or_else(|| {
            self.selected
                .and_then(|ix| self.items.get(ix))
                .map(|item| item.id)
        });
        self.items = items;
        self.kinds = kinds;
        let rows = self
            .items
            .iter()
            .map(|item| item_row(item, &self.kinds))
            .collect();
        grid::show_rows(&self.table, rows, cx);
        let selected = keep.and_then(|id| self.items.iter().position(|item| item.id == id));
        self.selected = selected;
        // 回写表格的选中：表格会再回报一次选中，回报只记下、不再回写（一来一回通知个不停）
        self.table.update(cx, |table, cx| match selected {
            Some(ix) => {
                table.set_selected_row(ix, cx);
                if reveal.is_some() {
                    table.scroll_to_row(ix, cx);
                }
            }
            None => table.clear_selection(cx),
        });
        cx.notify();
        Ok(())
    }

    /// 选中的那一行对应的项目。
    fn selected_item(&self) -> Option<&PayItem> {
        self.selected.and_then(|ix| self.items.get(ix))
    }
}

// ---------------------------------------------------------------------------
// 页面上的动作
// ---------------------------------------------------------------------------

impl PayRulesPage {
    /// 清单表的事件：点了一行就记下选中的行、清掉上一次停用被拒的话；使用者拖完了列边界就记住新的宽度。
    fn item_table_event(&mut self, event: &TableEvent, cx: &mut Context<Self>) {
        match event {
            // 只跟着记下，不回写表格（见 `ItemsSection::load`）
            TableEvent::SelectRow(row_ix) => {
                self.items.selected = Some(*row_ix);
                self.items.refusal = None;
                cx.notify();
            }
            TableEvent::ClearSelection => {
                self.items.selected = None;
                cx.notify();
            }
            TableEvent::ColumnWidthsChanged(widths) => {
                table_fit::after_column_resize(&self.items.table, widths, cx);
            }
            _ => {}
        }
    }

    /// 画"工资项目"卡片：标题和汇总、右上「新增项目…」、清单表、底部的「停用 / 启用」「修改…」，
    /// 停用被拒时最下面一条红色的说明。
    pub(super) fn render_items_card(&self, cx: &mut Context<PayRulesPage>) -> AnyElement {
        let muted = cx.theme().muted_foreground;
        let count = self.items.items.len();
        let count_text = format!("共 {count} 项");
        let summary = div()
            .id(SUMMARY_ID)
            .aria_label(count_text.clone())
            .test_support()
            .text_xs()
            .text_color(muted)
            .child(count_text.clone());
        let selected = self.items.selected_item();
        let stopped = selected.is_some_and(|item| item.status == ItemStatus::Inactive);
        // 停用是可逆的（随时能再启用），所以不弹确认框；平时是中性按钮、停上去才变红
        let toggle = if stopped {
            standard_button(TOGGLE_ID).secondary().label("启用")
        } else {
            metrics::quiet_danger_button(TOGGLE_ID, cx).label("停用")
        };
        let add = standard_button(ADD_ID)
            .primary()
            .label("新增项目…")
            .on_click(cx.listener(|this, _, window, cx| this.open_add_item(window, cx)));
        let actions = div()
            .h_flex()
            .items_center()
            .justify_end()
            .gap_2()
            .px_4()
            .py_3()
            .flex_shrink_0()
            .child(
                toggle
                    .disabled(selected.is_none())
                    .on_click(cx.listener(|this, _, window, cx| this.toggle_item(window, cx))),
            )
            .child(
                standard_button(EDIT_ID)
                    .primary()
                    .label("修改…")
                    .disabled(selected.is_none())
                    .on_click(cx.listener(|this, _, window, cx| this.open_edit_item(window, cx))),
            );
        let refusal = self.items.refusal.clone().map(|text| {
            div()
                .id(REFUSAL_ID)
                .test_support()
                .flex_shrink_0()
                .px_4()
                .pb_3()
                .child(
                    Alert::error(REFUSAL_INNER_ID, text)
                        .on_close(cx.listener(|this, _, _, cx| this.dismiss_item_refusal(cx))),
                )
                .into_any_element()
        });
        // 表格容器是纵向布局的定高容器：表格靠 flex_1 拿到高度（块容器里它缩回表头那么高）
        let me = cx.entity();
        widgets::card(cx)
            .id(CARD_ID)
            .aria_label(format!("工资项目，{count_text}"))
            .test_support()
            .flex_shrink_0()
            .h(px(CARD_HEIGHT))
            .child(widgets::card_header_actions_with("工资项目", summary, add))
            .child(
                div()
                    .id(TABLE_ID)
                    .test_support()
                    .flex_1()
                    .min_h_0()
                    .v_flex()
                    .child(grid::host(&self.items.table, &me)),
            )
            .child(actions)
            .children(refusal)
            .into_any_element()
    }

    /// 「新增项目…」：打开空白的表单。
    pub fn open_add_item(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.open_item_form(None, window, cx);
    }

    /// 「修改…」：修改选中的那一项。没有选中时什么都不做（按钮本来就是灰的）。
    pub fn open_edit_item(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(item) = self.items.selected_item().cloned() else {
            return;
        };
        self.open_item_form(Some(item), window, cx);
    }

    /// 打开表单的对话框：`original` 是 `None` 就是新增。新增时顺序默认带出"排在最后"（现有最大顺序加一）。
    /// 确认键交给 [`Self::save_item_form`]。
    fn open_item_form(
        &mut self,
        original: Option<PayItem>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let next_sort = self
            .items
            .items
            .iter()
            .map(|item| item.sort_order)
            .max()
            .map_or(0, |max| max.saturating_add(1));
        let title: SharedString = if original.is_none() {
            "新增工资项目".into()
        } else {
            "修改工资项目".into()
        };
        let kinds = self.items.kinds.clone();
        let form = cx.new(|cx| ItemForm::new(original, &kinds, next_sort, window, cx));
        let page = cx.weak_entity();
        let for_save = form.clone();
        support::form_dialog(
            title,
            px(DIALOG_WIDTH),
            &form,
            (SAVE_ID, "保存", false),
            move |window, cx| {
                if let Some(page) = page.upgrade() {
                    page.update(cx, |page, cx| page.save_item_form(&for_save, window, cx));
                }
            },
            window,
            cx,
        );
        self.items.form = Some(form);
        cx.notify();
    }

    /// 对话框里点了"保存"：先查界面自己认得出的"没填"（下拉没选、顺序不是整数、导出列不是列字母），有问题就画回
    /// 对应的那一栏；再交给服务层。成功后关掉对话框、选中并滚动到这一项、碰登记处（工资表的列名跟着变）。
    fn save_item_form(
        &mut self,
        form: &Entity<ItemForm>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let blanks = form.read(cx).blank_problems(cx);
        if !blanks.is_empty() {
            form.update(cx, |form, cx| form.show_problems(blanks, window, cx));
            cx.notify();
            return;
        }
        let mut item = form.read(cx).item(cx);
        match self.items.service.save_pay_item(&mut item) {
            Ok(created) => {
                window.close_dialog(cx);
                self.items.form = None;
                self.items.refusal = None;
                self.items.reveal = Some(item.id);
                self.after_change(window, cx);
                support::success(
                    format!(
                        "已{}工资项目「{}」",
                        if created { "新增" } else { "修改" },
                        item.name
                    ),
                    window,
                    cx,
                );
            }
            Err(AppError::Issues(issues)) => {
                form.update(cx, |form, cx| form.show_issues(issues, window, cx))
            }
            // 对不到某一栏的拒绝画在整个表单下面
            Err(error) => form.update(cx, |form, cx| form.show_form_problem(error.to_string(), cx)),
        }
        cx.notify();
    }

    /// 「停用」/「启用」选中的那一项：直接做，不用填原因（停用随时能再启用）。被服务层拒绝时（程序要用到的项目、
    /// 带公式的项目）话画在卡片里按钮的下面，同时弹一条出错通知，文字是服务层的。
    pub fn toggle_item(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(item) = self.items.selected_item().cloned() else {
            return;
        };
        let stopping = item.status == ItemStatus::Active;
        let mut next = item.clone();
        next.status = if stopping {
            ItemStatus::Inactive
        } else {
            ItemStatus::Active
        };
        match self.items.service.save_pay_item(&mut next) {
            Ok(_) => {
                self.items.refusal = None;
                self.after_change(window, cx);
                support::success(
                    format!(
                        "已{}「{}」",
                        if stopping { "停用" } else { "启用" },
                        item.name
                    ),
                    window,
                    cx,
                );
            }
            Err(error) => {
                // 文字是服务层的原话（`Issues` 作为一句话显示的就是它的第一条）
                let text = error.to_string();
                self.items.refusal = Some(text.clone());
                support::failure(text, window, cx);
            }
        }
        cx.notify();
    }

    /// 点掉卡片里"停用被拒"的那一条说明。
    fn dismiss_item_refusal(&mut self, cx: &mut Context<Self>) {
        self.items.refusal = None;
        cx.notify();
    }

    /// 按编码选中一项（界面测试用）；没有这一项时什么都不动。
    pub fn select_item(&mut self, code: &str, cx: &mut Context<Self>) {
        let Some(ix) = self.items.items.iter().position(|item| item.code == code) else {
            return;
        };
        self.items.selected = Some(ix);
        self.items.refusal = None;
        self.items
            .table
            .update(cx, |table, cx| table.set_selected_row(ix, cx));
        cx.notify();
    }

    /// 此刻清单里的全部项目（含停用的），按显示顺序。
    pub fn items(&self) -> &[PayItem] {
        &self.items.items
    }

    /// 表里选中的那一项。
    pub fn selected_item(&self) -> Option<PayItem> {
        self.items.selected_item().cloned()
    }

    /// 此刻打开着的"新增 / 修改工资项目"表单。保存成功之后是 `None`；对话框按 Esc、点取消关掉时它还在
    /// （见 `ItemsSection::form` 的说明），界面测试断言"对话框关掉了"要看对话框里的元素还在不在。
    pub fn item_form(&self) -> Option<&Entity<ItemForm>> {
        self.items.form.as_ref()
    }

    /// 停用 / 启用被服务层拒绝时的话。
    pub fn item_refusal(&self) -> Option<&str> {
        self.items.refusal.as_deref()
    }
}

// ---------------------------------------------------------------------------
// 表单的小件
// ---------------------------------------------------------------------------

/// 种类、数值来源、公式这三栏：预置且程序依赖的项目画成只读的文字，自定义项目是三个下拉。
enum Origin {
    Locked {
        kind: Entity<InputState>,
        source: Entity<InputState>,
        formula: Entity<InputState>,
    },
    Editable {
        kind: Choice,
        source: Choice,
        formula: Choice,
    },
}

/// 字段下面画的那几行，按先后：出错的说明（红）、核对提醒（橙）、写死的说明（次要色）。
#[derive(Default)]
struct Under {
    problem: Option<String>,
    hint: Option<String>,
    note: Option<&'static str>,
}

impl Under {
    fn is_empty(&self) -> bool {
        self.problem.is_none() && self.hint.is_none() && self.note.is_none()
    }
}

/// 给字段挂上下面那几行（一行都没有就原样返回）。`id` 是这一栏控件的编号：出错说明的编号是"编号-problem"，
/// 提醒是"编号-hint"，说明是"编号-note"（界面测试据此断言它们真的画在字段下面）。
fn described(field: Field, id: &'static str, under: Under) -> Field {
    if under.is_empty() {
        return field;
    }
    // 说明画在字段的绘制闭包里（画的时候才有主题色）；带编号的元素每次绘制现画，不存 `AnyElement`
    field.description_fn(move |_, cx| {
        let mut lines = div().v_flex().gap_1();
        if let Some(text) = &under.problem {
            lines = lines.child(widgets::problem_line(support::problem_id(id), text, cx));
        }
        if let Some(text) = &under.hint {
            lines = lines.child(widgets::hint_line(support::hint_id(id), text, cx));
        }
        if let Some(note) = under.note {
            lines = lines.child(
                div()
                    .id(support::note_id(id))
                    .test_support()
                    .child(note.to_string()),
            );
        }
        lines
    })
}

/// 服务层报回的 `field` 对应表单上的哪一栏（控件编号）；对不到的是 `None`，画在整个表单下面。
fn field_id_of(field: Option<&str>) -> Option<&'static str> {
    match field {
        Some(field) if field == FIELD_NAME => Some(NAME_ID),
        Some(field) if field == FIELD_KIND => Some(KIND_ID),
        Some(field) if field == FIELD_FORMULA => Some(FORMULA_ID),
        Some(field) if field == FIELD_IN_SOCIAL_TOTAL => Some(IN_SOCIAL_ID),
        _ => None,
    }
}

/// 建一个单行输入框。
fn input(
    value: &str,
    placeholder: &'static str,
    window: &mut Window,
    cx: &mut Context<ItemForm>,
) -> Entity<InputState> {
    cx.new(|cx| {
        InputState::new(window, cx)
            .default_value(value.to_string())
            .placeholder(placeholder)
    })
}

/// 顺序那一栏的文字换成顺序数：空着、不是 0 或正整数都是问题，文字给使用者看。
fn sort_order_of(text: &str) -> Result<u32, String> {
    if text.is_empty() {
        return Err(SORT_BLANK.to_string());
    }
    text.parse::<u32>()
        .map_err(|_| format!("顺序要填 0 或正整数（现在填的是「{text}」）"))
}

/// 导出列那一栏的文字换成列字母（存大写）：留空就是不导出；只认一个字母。
fn export_column_of(text: &str) -> Result<String, String> {
    if text.is_empty() {
        return Ok(String::new());
    }
    let letter = text.to_ascii_uppercase();
    if letter.len() == 1 && letter.bytes().all(|byte| byte.is_ascii_uppercase()) {
        Ok(letter)
    } else {
        Err(format!(
            "导出列要填现行表的一个列字母（如 K），不导出就留空（现在填的是「{text}」）"
        ))
    }
}

/// 类别的选项：第一项是"请选择"，后面是字典「工资项目类别」启用的取值（现在用的那一项停用了也留着、标明）。
/// 字典读不到时按枚举自己的叫法列出五种。
fn kind_options(kinds: &[(String, String, bool)], current: Option<&str>) -> Vec<(String, String)> {
    let all: Vec<(String, String, bool)> = if kinds.is_empty() {
        PayItemKind::ALL
            .iter()
            .map(|kind| (kind.as_str().to_string(), kind.label().to_string(), true))
            .collect()
    } else {
        kinds.to_vec()
    };
    let mut options = vec![(String::new(), NOT_CHOSEN.to_string())];
    options.extend(support::with_current(all, current));
    options
}

/// "请选择"加上 `values`（编码、名称）。
fn chosen(values: Vec<(String, String)>) -> Vec<(String, String)> {
    let mut options = vec![(String::new(), NOT_CHOSEN.to_string())];
    options.extend(values);
    options
}

/// 一项文本输入：说明在左上角，控件在下面；`under` 是控件下面的几行。
fn text_under(
    id: &'static str,
    label: &'static str,
    state: &Entity<InputState>,
    required: bool,
    under: Under,
    cx: &App,
) -> Field {
    let control = support::text_input(state, id, under.problem.is_some(), cx);
    described(
        field().label(label).required(required).child(control),
        id,
        under,
    )
}

/// 一项只读的说明（预置项目的类别、数值来源、公式；自定义项目没有公式时）：输入框保持原样、光标进得去。
fn locked_under(
    id: &'static str,
    label: &'static str,
    state: &Entity<InputState>,
    note: &'static str,
    cx: &App,
) -> Field {
    let control = support::text_input(state, id, false, cx).readonly(true);
    described(
        field().label(label).child(control),
        id,
        Under {
            note: Some(note),
            ..Under::default()
        },
    )
}

/// 一项必选的下拉：说明在左上角，控件在下面；`under` 是控件下面的几行。
fn choice_under(id: &'static str, label: &'static str, choice: &Choice, under: Under) -> Field {
    described(
        field()
            .label(label)
            .required(true)
            .child(choice.control(id)),
        id,
        under,
    )
}

// ---------------------------------------------------------------------------
// 新增 / 修改项目的表单
// ---------------------------------------------------------------------------

/// 新增 / 修改一个工资项目的表单（对话框内容，界面分册 2.4.4）。
pub struct ItemForm {
    /// 正在修改的项目；新增时是 `None`。编号、编码、是不是程序依赖的、状态、导出表头都从它带过来，表单不改。
    original: Option<PayItem>,
    /// 种类、数值来源、公式三栏。
    origin: Origin,
    /// 自定义项目的数值来源不是"按公式算"时，公式那一栏显示的只读文字（"—"）。
    blank_formula: Entity<InputState>,
    name: Entity<InputState>,
    sort: Entity<InputState>,
    export_column: Entity<InputState>,
    note: Entity<TextareaState>,
    tax_attribute: Choice,
    rounding: Choice,
    in_gross: bool,
    in_social_total: bool,
    in_union_base: bool,
    /// 某一栏的问题，按先后：控件编号和文字。
    problems: Vec<(&'static str, String)>,
    /// 不属于某一栏的问题：服务层一般性的拒绝。
    form_problem: Option<String>,
}

impl ItemForm {
    /// 打开表单。修改时各项带出这个项目现在的值；新增时名称空着、顺序带出 `next_sort`、种类和数值来源等使用者选，
    /// 计税属性"与计税无关"、取整"到分"（存库的默认值），三个勾选框都不勾。**没有编码一栏**：新增项目的编码由服务层起。
    pub(super) fn new(
        original: Option<PayItem>,
        kinds: &[(String, String, bool)],
        next_sort: u32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let current = original.as_ref();
        let (origin, blank_formula) = match current.filter(|item| item.builtin) {
            Some(item) => (
                Origin::Locked {
                    kind: input(item.kind.label(), "", window, cx),
                    source: input(item.source.label(), "", window, cx),
                    formula: input(
                        item.formula.map_or(DASH, |formula| formula.label()),
                        "",
                        window,
                        cx,
                    ),
                },
                // 预置项目的公式一栏用的是上面那个只读的输入框，这一个只是放着不用
                input(DASH, "", window, cx),
            ),
            None => {
                let kind_code = current.map(|item| item.kind.as_str());
                (
                    Origin::Editable {
                        kind: Choice::new(&kind_options(kinds, kind_code), kind_code, window, cx),
                        source: Choice::new(
                            &chosen(
                                PaySource::ALL
                                    .iter()
                                    .map(|source| {
                                        (source.as_str().to_string(), source.label().to_string())
                                    })
                                    .collect(),
                            ),
                            current.map(|item| item.source.as_str()),
                            window,
                            cx,
                        ),
                        formula: Choice::new(
                            &chosen(
                                PayFormula::ALL
                                    .iter()
                                    .map(|formula| {
                                        (formula.as_str().to_string(), formula.label().to_string())
                                    })
                                    .collect(),
                            ),
                            current
                                .and_then(|item| item.formula)
                                .map(|formula| formula.as_str()),
                            window,
                            cx,
                        ),
                    },
                    input(DASH, "", window, cx),
                )
            }
        };
        let name = input(
            current.map_or("", |item| item.name.as_str()),
            NAME_PLACEHOLDER,
            window,
            cx,
        );
        let sort = input(
            &current
                .map_or(next_sort, |item| item.sort_order)
                .to_string(),
            SORT_PLACEHOLDER,
            window,
            cx,
        );
        let export_column = input(
            current.map_or("", |item| item.export_column.as_str()),
            EXPORT_PLACEHOLDER,
            window,
            cx,
        );
        let note = cx.new(|cx| {
            TextareaState::new(window, cx)
                .default_value(current.map_or("", |item| item.note.as_str()))
                .placeholder(NOTE_PLACEHOLDER)
        });
        let tax_attribute = Choice::new(
            &TaxAttribute::ALL
                .iter()
                .map(|attribute| {
                    (
                        attribute.as_str().to_string(),
                        attribute.label().to_string(),
                    )
                })
                .collect::<Vec<_>>(),
            current.map(|item| item.tax_attribute.as_str()),
            window,
            cx,
        );
        let rounding = Choice::new(
            &Rounding::ALL
                .iter()
                .map(|rounding| (rounding.as_str().to_string(), rounding.label().to_string()))
                .collect::<Vec<_>>(),
            current.map(|item| item.rounding.as_str()),
            window,
            cx,
        );

        // 内容一改就清掉这一栏上一次的提示，并让表单重画（"照发不计税"的提醒、公式那一栏的样子都跟着当前的选择变）。
        // 只认内容改动：光标移进、移出不清提示（见 support::content_changed）
        for (state, id) in [
            (&name, NAME_ID),
            (&sort, SORT_ID),
            (&export_column, EXPORT_ID),
        ] {
            cx.subscribe_in(state, window, move |this, _, event: &InputEvent, _, cx| {
                if support::content_changed(event) {
                    this.edited(id, cx);
                }
            })
            .detach();
        }
        cx.subscribe_in(&note, window, |this, _, event: &InputEvent, _, cx| {
            if support::content_changed(event) {
                this.edited(NOTE_ID, cx);
            }
        })
        .detach();
        // 程序改下拉的选中项不发事件，这里订阅到的都是使用者选了一项
        if let Origin::Editable {
            kind,
            source,
            formula,
        } = &origin
        {
            for (choice, id) in [(kind, KIND_ID), (source, SOURCE_ID), (formula, FORMULA_ID)] {
                cx.subscribe_in(
                    choice.entity(),
                    window,
                    move |this, _, _: &SelectEvent<Vec<String>>, _, cx| this.edited(id, cx),
                )
                .detach();
            }
        }
        // 三个勾选框先从 `current` 读出来：下面的 `Self { original, .. }` 要把 `original` 搬走
        let (in_gross, in_social_total, in_union_base) = current
            .map(|item| (item.in_gross, item.in_social_total, item.in_union_base))
            .unwrap_or((false, false, false));
        Self {
            original,
            origin,
            blank_formula,
            name,
            sort,
            export_column,
            note,
            tax_attribute,
            rounding,
            in_gross,
            in_social_total,
            in_union_base,
            problems: Vec::new(),
            form_problem: None,
        }
    }

    /// 某一栏改了：清掉这一栏上一次的提示和整个表单的拒绝，重画。
    fn edited(&mut self, id: &'static str, cx: &mut Context<Self>) {
        self.problems.retain(|(field, _)| *field != id);
        self.form_problem = None;
        cx.notify();
    }

    /// 此刻的数值来源（自定义项目才有下拉；预置项目是 `None`）。
    fn source_code(&self, cx: &App) -> Option<String> {
        match &self.origin {
            Origin::Editable { source, .. } => source.code(cx),
            Origin::Locked { .. } => None,
        }
    }

    /// 数值来源是"按公式算"的自定义项目：公式那一栏才是下拉（预置项目恒为假，它的公式一栏只读）。
    pub fn picks_formula(&self, cx: &App) -> bool {
        self.source_code(cx).as_deref() == Some(PaySource::Formula.as_str())
    }

    /// 此刻填的项目。没填的或认不出的下拉保持默认值，由保存前的"没填"检查或服务层去拦。
    pub fn item(&self, cx: &App) -> PayItem {
        let text = |state: &Entity<InputState>| state.read(cx).value().trim().to_string();
        let mut item = match &self.original {
            Some(original) => original.clone(),
            None => PayItem {
                id: PayItemId(0),
                // 编码留空：由服务层起一个
                code: String::new(),
                name: String::new(),
                kind: PayItemKind::Input,
                source: PaySource::Manual,
                formula: None,
                in_gross: false,
                in_social_total: false,
                tax_attribute: TaxAttribute::None,
                in_union_base: false,
                rounding: Rounding::Cent,
                export_column: String::new(),
                export_header: String::new(),
                sort_order: 0,
                status: ItemStatus::Active,
                builtin: false,
                note: String::new(),
            },
        };
        item.name = text(&self.name);
        if let Ok(sort_order) = sort_order_of(&text(&self.sort)) {
            item.sort_order = sort_order;
        }
        // 程序依赖的项目这三样沿用库里的（服务层也这么做），这里只读自定义项目的下拉
        if let Origin::Editable {
            kind,
            source,
            formula,
        } = &self.origin
        {
            item.kind = kind
                .code(cx)
                .and_then(|code| PayItemKind::from_text(&code))
                .unwrap_or(item.kind);
            item.source = source
                .code(cx)
                .and_then(|code| PaySource::from_text(&code))
                .unwrap_or(item.source);
            // 不是"按公式算"的项目公式槽为空；是的话取下拉选的（没选也是空，由服务层说）
            item.formula = (item.source == PaySource::Formula)
                .then(|| formula.code(cx))
                .flatten()
                .and_then(|code| PayFormula::from_text(&code));
        }
        item.in_gross = self.in_gross;
        item.in_social_total = self.in_social_total;
        item.in_union_base = self.in_union_base;
        item.tax_attribute = self
            .tax_attribute
            .code(cx)
            .and_then(|code| TaxAttribute::from_text(&code))
            .unwrap_or(item.tax_attribute);
        item.rounding = self
            .rounding
            .code(cx)
            .and_then(|code| Rounding::from_text(&code))
            .unwrap_or(item.rounding);
        if let Ok(letter) = export_column_of(&text(&self.export_column)) {
            item.export_column = letter;
        }
        item.note = self.note.read(cx).value().trim().to_string();
        item
    }

    /// 界面自己认得出的"没填"：类别、数值来源没选（预置项目的这两栏是只读的，不用查）；顺序不是 0 或正整数；
    /// 导出列不是列字母。每一条落在对应的那一栏。
    pub(super) fn blank_problems(&self, cx: &App) -> Vec<(&'static str, String)> {
        let mut problems = Vec::new();
        if let Origin::Editable { kind, source, .. } = &self.origin {
            let unchosen = |choice: &Choice| choice.code(cx).is_none_or(|code| code.is_empty());
            if unchosen(kind) {
                problems.push((KIND_ID, "请选择类别".to_string()));
            }
            if unchosen(source) {
                problems.push((SOURCE_ID, "请选择数值来源".to_string()));
            }
        }
        if let Err(message) = sort_order_of(&self.typed_text(SORT_ID, cx)) {
            problems.push((SORT_ID, message));
        }
        if let Err(message) = export_column_of(&self.typed_text(EXPORT_ID, cx)) {
            problems.push((EXPORT_ID, message));
        }
        problems
    }

    /// 界面自己查出来的"没填"：画回对应的那一栏，光标放到第一个出错的输入框上。
    pub(super) fn show_problems(
        &mut self,
        problems: Vec<(&'static str, String)>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.clear_problems();
        self.problems = problems;
        self.focus_first_problem(window, cx);
        cx.notify();
    }

    /// 服务层按字段报回的问题：每一条画到对应的那一栏下面，光标放到第一个出错的输入框上；对不到栏的画在整个表单下面。
    pub(super) fn show_issues(
        &mut self,
        issues: Issues,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.clear_problems();
        for error in issues.errors {
            match field_id_of(error.field) {
                Some(id) => self.problems.push((id, error.message)),
                None => self.form_problem = Some(error.message),
            }
        }
        self.focus_first_problem(window, cx);
        cx.notify();
    }

    /// 服务层一般性的拒绝：画在整个表单下面。
    pub(super) fn show_form_problem(&mut self, text: String, cx: &mut Context<Self>) {
        self.clear_problems();
        self.form_problem = Some(text);
        cx.notify();
    }

    fn clear_problems(&mut self) {
        self.problems.clear();
        self.form_problem = None;
    }

    /// 出错的输入框里排在前面的那一个拿到光标（名称、顺序、导出列；下拉和勾选框没有输入框，说明画在下面就行）。
    fn focus_first_problem(&self, window: &mut Window, cx: &mut Context<Self>) {
        let state = [NAME_ID, SORT_ID, EXPORT_ID]
            .into_iter()
            .find(|id| self.problem_of(id).is_some())
            .map(|id| match id {
                SORT_ID => self.sort.clone(),
                EXPORT_ID => self.export_column.clone(),
                _ => self.name.clone(),
            });
        if let Some(state) = state {
            state.update(cx, |input, cx| input.focus(window, cx));
        }
    }

    /// 发放项既不计入应发、计税属性又是"与计税无关"：这一项照发不计税，给一句提醒（`UNTAXED_HINT`）。
    /// 只是提醒，不拦保存（总纲 3.4 的说明）。类别还没选、或者不是发放项时没有这一句。
    pub fn untaxed_hint(&self, cx: &App) -> Option<&'static str> {
        let kind = match &self.origin {
            Origin::Locked { .. } => self.original.as_ref().map(|item| item.kind),
            Origin::Editable { kind, .. } => {
                kind.code(cx).and_then(|code| PayItemKind::from_text(&code))
            }
        };
        (kind == Some(PayItemKind::Earning)
            && !self.in_gross
            && self.tax_attribute.code(cx).as_deref() == Some(TaxAttribute::None.as_str()))
        .then_some(UNTAXED_HINT)
    }

    /// 是不是预置且程序依赖的项目（类别、数值来源、公式三栏只读）。
    pub fn is_locked(&self) -> bool {
        matches!(self.origin, Origin::Locked { .. })
    }

    /// 某一栏此刻的文字（名称、顺序、导出列；去掉首尾空白）。
    pub fn typed_text(&self, id: &'static str, cx: &App) -> String {
        let state = match id {
            SORT_ID => &self.sort,
            EXPORT_ID => &self.export_column,
            _ => &self.name,
        };
        state.read(cx).value().trim().to_string()
    }

    /// 某一栏的问题（服务层拒绝时的话，或界面自己查出来的"没填"）。
    pub fn problem_of(&self, id: &str) -> Option<&str> {
        self.problems
            .iter()
            .find(|(field, _)| *field == id)
            .map(|(_, text)| text.as_str())
    }

    /// 不属于某一栏的问题。
    pub fn form_problem(&self) -> Option<&str> {
        self.form_problem.as_deref()
    }

    /// 三个勾选框此刻的状态：计入应发工资、计入社保公积金合计、计入工会经费基数。
    pub fn checks(&self) -> (bool, bool, bool) {
        (self.in_gross, self.in_social_total, self.in_union_base)
    }

    // -------
    // 往控件里填（界面测试用）。程序填值不发输入框的事件，所以每一处都顺手清掉这一栏的提示。
    // -------

    /// 把名称填成 `text`。
    pub fn type_name(&mut self, text: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.name
            .update(cx, |input, cx| input.set_value(text, window, cx));
        self.edited(NAME_ID, cx);
    }

    /// 把顺序填成 `text`。
    pub fn type_sort(&mut self, text: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.sort
            .update(cx, |input, cx| input.set_value(text, window, cx));
        self.edited(SORT_ID, cx);
    }

    /// 把导出列填成 `text`。
    pub fn type_export_column(&mut self, text: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.export_column
            .update(cx, |input, cx| input.set_value(text, window, cx));
        self.edited(EXPORT_ID, cx);
    }

    /// 把说明填成 `text`。
    pub fn type_note(&mut self, text: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.note
            .update(cx, |note, cx| note.set_value(text, window, cx));
        self.edited(NOTE_ID, cx);
    }

    /// 按编码选中类别（预置项目的这一栏只读，什么都不动）。
    pub fn pick_kind(&mut self, code: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.pick_choice(
            |origin| match origin {
                Origin::Editable { kind, .. } => Some(kind),
                Origin::Locked { .. } => None,
            },
            KIND_ID,
            code,
            window,
            cx,
        );
    }

    /// 按编码选中数值来源（预置项目的这一栏只读，什么都不动）。
    pub fn pick_source(&mut self, code: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.pick_choice(
            |origin| match origin {
                Origin::Editable { source, .. } => Some(source),
                Origin::Locked { .. } => None,
            },
            SOURCE_ID,
            code,
            window,
            cx,
        );
    }

    /// 按编码选中公式（只有数值来源是"按公式算"的自定义项目才有这一栏）。
    pub fn pick_formula(&mut self, code: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.pick_choice(
            |origin| match origin {
                Origin::Editable { formula, .. } => Some(formula),
                Origin::Locked { .. } => None,
            },
            FORMULA_ID,
            code,
            window,
            cx,
        );
    }

    /// 按编码选中计税属性。
    pub fn pick_tax_attribute(&mut self, code: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.tax_attribute.select(code, window, cx);
        self.edited(TAX_ID, cx);
    }

    /// 按编码选中取整方式。
    pub fn pick_rounding(&mut self, code: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.rounding.select(code, window, cx);
        self.edited(ROUNDING_ID, cx);
    }

    /// 选中 `pick` 挑出来的那个下拉里编码为 `code` 的一项；没有这个下拉（预置项目）或没有这个编码时什么都不动。
    fn pick_choice(
        &mut self,
        pick: impl Fn(&Origin) -> Option<&Choice>,
        id: &'static str,
        code: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(choice) = pick(&self.origin) else {
            return;
        };
        choice.select(code, window, cx);
        self.edited(id, cx);
    }

    /// 勾上或去掉"计入应发工资"。
    pub fn set_in_gross(&mut self, on: bool, cx: &mut Context<Self>) {
        self.in_gross = on;
        self.edited(IN_GROSS_ID, cx);
    }

    /// 勾上或去掉"计入社保公积金合计"。
    pub fn set_in_social_total(&mut self, on: bool, cx: &mut Context<Self>) {
        self.in_social_total = on;
        self.edited(IN_SOCIAL_ID, cx);
    }

    /// 勾上或去掉"计入工会经费基数"。
    pub fn set_in_union_base(&mut self, on: bool, cx: &mut Context<Self>) {
        self.in_union_base = on;
        self.edited(IN_UNION_ID, cx);
    }
}

impl Render for ItemForm {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let problem = |id: &'static str| self.problem_of(id).map(str::to_string);
        let under = |id: &'static str, note: Option<&'static str>| Under {
            problem: problem(id),
            hint: None,
            note,
        };

        let name = text_under(NAME_ID, "名称", &self.name, true, under(NAME_ID, None), cx);
        let sort = text_under(
            SORT_ID,
            "顺序",
            &self.sort,
            true,
            under(SORT_ID, Some(SORT_NOTE)),
            cx,
        );
        let (kind, source, formula) = match &self.origin {
            Origin::Locked {
                kind,
                source,
                formula,
            } => (
                locked_under(KIND_ID, "类别", kind, LOCKED_NOTE, cx),
                locked_under(SOURCE_ID, "数值来源", source, LOCKED_NOTE, cx),
                locked_under(FORMULA_ID, "公式", formula, LOCKED_FORMULA_NOTE, cx),
            ),
            Origin::Editable {
                kind,
                source,
                formula,
            } => {
                let formula_field = if self.picks_formula(cx) {
                    choice_under(
                        FORMULA_ID,
                        "公式",
                        formula,
                        under(FORMULA_ID, Some(FORMULA_NOTE)),
                    )
                } else {
                    locked_under(FORMULA_ID, "公式", &self.blank_formula, NO_FORMULA_NOTE, cx)
                };
                (
                    choice_under(KIND_ID, "类别", kind, under(KIND_ID, None)),
                    choice_under(SOURCE_ID, "数值来源", source, under(SOURCE_ID, None)),
                    formula_field,
                )
            }
        };
        let tax = choice_under(
            TAX_ID,
            "计税属性",
            &self.tax_attribute,
            Under {
                problem: problem(TAX_ID),
                // "这一项照发不计税"只是提醒，不拦保存：出错说明没有画着的时候才画它
                hint: if self.problem_of(TAX_ID).is_some() {
                    None
                } else {
                    self.untaxed_hint(cx).map(str::to_string)
                },
                note: None,
            },
        );
        // 三个勾选框排成一行放在一个字段里（它们是同一组属性）；"扣款项不能同时勾两处"的提示画在这一行的下面
        let checks = described(
            field().label("计入哪些合计").col_span(2).child(
                div()
                    .h_flex()
                    .flex_wrap()
                    .gap_x_6()
                    .gap_y_2()
                    .child(
                        Checkbox::new(IN_GROSS_ID)
                            .label("计入应发工资")
                            .checked(self.in_gross)
                            .on_click(cx.listener(|this, checked: &bool, _, cx| {
                                this.set_in_gross(*checked, cx)
                            })),
                    )
                    .child(
                        Checkbox::new(IN_SOCIAL_ID)
                            .label("计入社保公积金合计")
                            .checked(self.in_social_total)
                            .on_click(cx.listener(|this, checked: &bool, _, cx| {
                                this.set_in_social_total(*checked, cx)
                            })),
                    )
                    .child(
                        Checkbox::new(IN_UNION_ID)
                            .label("计入工会经费基数")
                            .checked(self.in_union_base)
                            .on_click(cx.listener(|this, checked: &bool, _, cx| {
                                this.set_in_union_base(*checked, cx)
                            })),
                    ),
            ),
            IN_SOCIAL_ID,
            under(IN_SOCIAL_ID, None),
        );
        let rounding = choice_under(
            ROUNDING_ID,
            "取整方式",
            &self.rounding,
            under(ROUNDING_ID, None),
        );
        let export = text_under(
            EXPORT_ID,
            "导出列",
            &self.export_column,
            false,
            under(EXPORT_ID, Some(EXPORT_NOTE)),
            cx,
        );
        let note = field().label("说明（可不填）").col_span(2).child(
            div()
                .id(NOTE_ID)
                .test_support()
                .child(Textarea::new(&self.note).h(px(NOTE_AREA_HEIGHT))),
        );
        // 不属于某一栏的问题画在整个表单下面（带编号的元素先画好，不放进组件库的闭包）
        let form_problem = self
            .form_problem
            .as_ref()
            .map(|text| widgets::problem_line(FORM_PROBLEM_ID, text, cx).into_any_element());

        div()
            .id(FORM_ID)
            .test_support()
            .v_flex()
            .gap_3()
            .p_4()
            .child(
                Form::new()
                    .columns(2)
                    .child(name)
                    .child(sort)
                    .child(kind)
                    .child(source)
                    .child(formula)
                    .child(tax)
                    .child(checks)
                    .child(rounding)
                    .child(export)
                    .child(note),
            )
            .children(form_problem)
    }
}
