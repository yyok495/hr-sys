//! 数据字典页：左侧是字典类型（按分组），右侧是选中字典的取值表，可以新增、修改、合并。
//!
//! 取值不做物理删除：不用的取值"停用"；重复的取值"合并"到另一个，业务数据一起改写，
//! 合并之前程序自动备份数据（服务层负责）。系统内置的字典只读。

use std::collections::HashMap;
use std::sync::Arc;

use gpui_kit::assets::IconName;
use gpui_kit::component::WindowExt;
use gpui_kit::component::button::ButtonVariants as _;
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::form::{Field, Form, field};
use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::select::{Select, SelectState};
use gpui_kit::component::table::{
    Column, ColumnSort, DataTable, TableDelegate, TableEvent, TableState,
};
use gpui_kit::component::tag::Tag;
use gpui_kit::component::{ActiveTheme, Disableable, Icon, IndexPath, Sizable, StyledExt};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, AppContext, Context, Div, ElementId, Entity, InteractiveElement, IntoElement,
    ParentElement, Render, Stateful, StatefulInteractiveElement, Styled, TestSupportExt, Window,
    div, px,
};

use hr_app::{DictItem, DictType, DictionaryGroup, HrService};
use hr_domain::model::codes;
use hr_domain::pay_model::PayPolicy;

use crate::grid::{self, TagKind};
use crate::metrics::{
    CONTROL_HEIGHT, HEADER_ROW_HEIGHT, ROW_HEIGHT, standard_button, standard_input,
};
use crate::support::{self, DataHub, Pick, form_dialog, success, text_field};
use crate::table_fit::{self, ColumnWidths, FitsColumns, MIN_COLUMN_WIDTH};
use crate::widgets;

/// 取值表的各列：键、标题、基准宽度、是否右对齐。
///
/// 基准宽度是各列的最小宽度：右侧卡片更窄时表格横向滚动，更宽时多出来的宽度按比例分给各列。
/// 合计 800px：1366 × 768 下右侧卡片里的表格约 808px 宽，合计超过它时"被引用"那一列被挤出可视区、
/// 出横向滚动条（2026-12-25 真实窗口截图看到的，原来"说明"是 278px、合计 816px）。
const COLUMNS: [(&str, &str, f32, bool); 6] = [
    ("code", "编码", 130., false),
    ("name", "名称", 140., false),
    ("sort_order", "排序", 72., true),
    ("note", "说明", 262., false),
    ("status", "状态", 100., false),
    ("reference_count", "被引用", 96., true),
];

/// 字典类型列表保持数据源里的顺序，所以这里不做自定义排序。
const GROUPS: [DictionaryGroup; 3] = [
    DictionaryGroup::Business,
    DictionaryGroup::NationalStandard,
    DictionaryGroup::SystemBuiltIn,
];

/// 左侧字典类型列表的宽度。
const SIDE_WIDTH: gpui_kit::Pixels = px(264.);

/// 取值表的表格委托：负责列定义、排序和画单元格。
struct DictItemDelegate {
    items: Vec<DictItem>,
    /// 各列宽度，跟着表格的实际宽度伸缩。
    widths: ColumnWidths,
}

impl DictItemDelegate {
    fn new(items: Vec<DictItem>) -> Self {
        let widths = ColumnWidths::new(COLUMNS.iter().map(|(_, _, width, _)| px(*width)));
        Self { items, widths }
    }
}

impl FitsColumns for DictItemDelegate {
    fn column_widths(&mut self) -> &mut ColumnWidths {
        &mut self.widths
    }
}

impl TableDelegate for DictItemDelegate {
    fn columns_count(&self, _: &App) -> usize {
        COLUMNS.len()
    }

    fn rows_count(&self, _: &App) -> usize {
        self.items.len()
    }

    // 斑马纹只画在数据行上，见 grid::zebra_row
    fn render_tr(
        &mut self,
        row_ix: usize,
        _: &mut Window,
        cx: &mut Context<TableState<Self>>,
    ) -> Stateful<Div> {
        grid::zebra_row(row_ix, cx)
    }

    fn column(&self, col_ix: usize, _: &App) -> Column {
        let (key, title, _, numeric) = COLUMNS[col_ix];
        Column::new(key, title)
            .sortable()
            .resizable(true)
            .movable(false)
            .width(self.widths.get(col_ix))
            .min_width(px(MIN_COLUMN_WIDTH))
            .when(numeric, |column| column.text_right())
    }

    // 各列铺满表格之后，末尾不再留组件库默认的空隙
    fn render_last_empty_col(
        &mut self,
        _: &mut Window,
        _: &mut Context<TableState<Self>>,
    ) -> impl IntoElement {
        table_fit::trailing_column()
    }

    fn perform_sort(
        &mut self,
        col_ix: usize,
        sort: ColumnSort,
        _: &mut Window,
        _: &mut Context<TableState<Self>>,
    ) {
        // 默认顺序就是排序值；其余各列按显示文字排
        let key = |item: &DictItem| -> String {
            match COLUMNS[col_ix].0 {
                "code" => item.code.clone(),
                "name" => item.name.clone(),
                "sort_order" => format!("{:04}", item.sort_order),
                "note" => item.description.clone(),
                "reference_count" => format!("{:08}", item.reference_count),
                _ => item.enabled.to_string(),
            }
        };
        match sort {
            ColumnSort::Default => self
                .items
                .sort_by_key(|item| (item.sort_order, item.code.clone())),
            ColumnSort::Ascending => self.items.sort_by_key(key),
            ColumnSort::Descending => self.items.sort_by_key(|item| std::cmp::Reverse(key(item))),
        }
    }

    fn render_td(
        &mut self,
        row_ix: usize,
        col_ix: usize,
        _: &mut Window,
        cx: &mut Context<TableState<Self>>,
    ) -> impl IntoElement {
        let Some(item) = self.items.get(row_ix) else {
            return div().into_any_element();
        };
        let theme = cx.theme();
        let cell = |text: String| div().child(text);
        match COLUMNS[col_ix].0 {
            // 编码用等宽字体
            "code" => cell(item.code.clone())
                .font_family(theme.mono_font_family.clone())
                .text_color(theme.muted_foreground)
                .into_any_element(),
            "name" => cell(item.name.clone()).into_any_element(),
            "sort_order" => cell(item.sort_order.to_string()).into_any_element(),
            "note" => {
                if item.description.is_empty() {
                    cell("—".to_string())
                        .text_color(theme.muted_foreground)
                        .into_any_element()
                } else {
                    cell(item.description.clone()).into_any_element()
                }
            }
            "status" => {
                // 标签外面套一层横向布局才保持自身宽度：直接放进单元格会被拉伸成整格宽，列一宽就成了长条
                let enabled = item.enabled;
                let kind = if enabled {
                    TagKind::Success
                } else {
                    TagKind::Neutral
                };
                div()
                    .h_flex()
                    .child(grid::status_tag(
                        kind,
                        if enabled { "启用" } else { "停用" },
                        cx,
                    ))
                    .into_any_element()
            }
            _ => cell(format!("{} 条", item.reference_count)).into_any_element(),
        }
    }
}

/// 新增或修改一个取值的表单（对话框内容）。
pub struct ItemForm {
    /// 正在修改的取值；新增时是 `None`。
    original: Option<DictItem>,
    type_code: String,
    type_name: String,
    name: Entity<InputState>,
    code: Entity<InputState>,
    description: Entity<InputState>,
    /// 「在岗状态」取值的工资口径；别的字典没有这一栏，是 `None`。
    /// 下拉停在"（未填）"上表示没指定，新建工资月份取名单时按取值编码的默认口径算。
    pay_policy: Option<Pick>,
    enabled: bool,
    name_error: Option<String>,
}

impl ItemForm {
    fn new(
        original: Option<DictItem>,
        type_code: &str,
        type_name: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut text = |value: &str, placeholder: &'static str, cx: &mut Context<Self>| {
            cx.new(|cx| {
                InputState::new(window, cx)
                    .default_value(value.to_string())
                    .placeholder(placeholder)
            })
        };
        let name = text(
            original.as_ref().map_or("", |item| item.name.as_str()),
            "例如：中层管理人员",
            cx,
        );
        let code = text(
            original.as_ref().map_or("", |item| item.code.as_str()),
            "留空则按名称自动生成",
            cx,
        );
        let description = text(
            original
                .as_ref()
                .map_or("", |item| item.description.as_str()),
            "这个取值的含义或适用范围",
            cx,
        );
        // 只有「在岗状态」的取值带工资口径（决定这个状态的人进不进工资表，二期）；
        // 修改时带出库里存的口径，没存过（升级前的取值、新增的取值）停在"（未填）"上。
        let pay_policy = (type_code == codes::dict::EMPLOYMENT_STATUS).then(|| {
            let selected = original
                .as_ref()
                .and_then(|item| item.attrs.pay)
                .map(|policy| policy.as_str());
            Pick::new(&pay_policy_options(), selected, window, cx)
        });
        // 名称一改，上一次"没填名称"的提示就该消失（只认内容改动，光标移进移出不算）
        cx.subscribe_in(&name, window, |this, _, event: &InputEvent, _, cx| {
            if crate::support::content_changed(event) && this.name_error.take().is_some() {
                cx.notify();
            }
        })
        .detach();
        Self {
            original,
            type_code: type_code.to_string(),
            type_name: type_name.to_string(),
            name,
            code,
            description,
            pay_policy,
            enabled: true,
            name_error: None,
        }
    }

    /// 表单里填的内容；编码在新增且留空时由服务层生成。
    fn item(&self, cx: &App) -> DictItem {
        let value = |state: &Entity<InputState>| state.read(cx).value().trim().to_string();
        // 工资口径只挂在「在岗状态」的取值上；停在"（未填）"或没有这一栏（别的字典）时留空，
        // 新建工资月份取名单时按取值编码的默认口径兜底，服务层原样保存
        let pay = self
            .pay_policy
            .as_ref()
            .and_then(|pick| pick.value(cx).and_then(|code| PayPolicy::from_text(&code)));
        match &self.original {
            Some(original) => {
                // 名册口径等别的属性原样沿用，只更新工资口径这一项
                let mut attrs = original.attrs;
                attrs.pay = pay;
                DictItem {
                    name: value(&self.name),
                    description: value(&self.description),
                    enabled: self.enabled,
                    attrs,
                    ..original.clone()
                }
            }
            None => DictItem {
                type_code: self.type_code.clone(),
                code: value(&self.code),
                name: value(&self.name),
                sort_order: 0,
                description: value(&self.description),
                enabled: self.enabled,
                attrs: hr_domain::model::ItemAttrs {
                    pay,
                    ..Default::default()
                },
                builtin: false,
                reference_count: 0,
            },
        }
    }

    /// 按编码选中工资口径（界面测试用）；`None` 选回"（未填）"，也就是按取值编码的默认口径。
    /// 不是「在岗状态」的表单没有这一栏，什么都不动。
    pub fn pick_pay_policy(
        &mut self,
        code: Option<&str>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(pick) = self.pay_policy.as_ref() else {
            return;
        };
        match code {
            Some(code) => pick.select(code, window, cx),
            // "（未填）"在下拉里是第 0 项；Pick 只提供按编码选中的入口，空项从它暴露的状态上直接选
            None => pick.entity().update(cx, |state, cx| {
                state.set_selected_index(Some(IndexPath::new(0)), window, cx)
            }),
        }
        cx.notify();
    }

    /// 工资口径这一栏此刻显示的名称（界面测试用）；表单没有这一栏时是空串。
    pub fn pay_policy_name(&self, cx: &App) -> String {
        self.pay_policy
            .as_ref()
            .map_or_else(String::new, |pick| pick.name(cx))
    }
}

/// 工资口径下拉的选项：编码按存库的文字（`PayPolicy::as_str`）存进取值属性 `ItemAttrs.pay`，名称给使用者看。
fn pay_policy_options() -> Vec<(String, String)> {
    PayPolicy::ALL
        .iter()
        .map(|policy| (policy.as_str().to_string(), policy.label().to_string()))
        .collect()
}

/// 「在岗状态」取值的工资口径一栏：下拉停在"（未填）"上表示没指定，新建工资月份取名单时按取值编码的默认口径算。
fn pay_policy_field(pick: &Pick) -> Field {
    field()
        .label("工资口径")
        .description("决定这个状态的人进不进工资表、按哪一种发法；新建工资月份取名单时用")
        .child(
            Select::new(pick.entity())
                .id("dict-pay-policy")
                .w_full()
                .h(CONTROL_HEIGHT),
        )
}

impl Render for ItemForm {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let creating = self.original.is_none();
        // 编码一经使用不再修改，所以修改时不显示
        let code = creating.then(|| {
            field()
                .label("编码")
                .description("数据里实际保存的值；留空则按名称自动生成。一经使用不再修改")
                .child(standard_input(&self.code).id("dict-item-code"))
        });
        div()
            .id("dict-item-form")
            .test_support()
            .v_flex()
            .py_2()
            .child(
                Form::new()
                    .child(
                        field()
                            .label("字典")
                            .child(div().text_sm().child(self.type_name.clone())),
                    )
                    .child(text_field(
                        "dict-item-name",
                        "名称",
                        &self.name,
                        true,
                        self.name_error.as_deref(),
                        cx,
                    ))
                    .children(code)
                    .child(text_field(
                        "dict-item-description",
                        "说明",
                        &self.description,
                        false,
                        None,
                        cx,
                    ))
                    // 「在岗状态」才有工资口径；别的字典没有属性，这里不显示
                    .when_some(self.pay_policy.as_ref(), |form, pick| {
                        form.child(pay_policy_field(pick))
                    })
                    .child(
                        field().label("状态").child(
                            Checkbox::new("dict-item-enabled")
                                .label("启用（停用后不再出现在下拉里，已有数据照常显示原名称）")
                                .checked(self.enabled)
                                .on_click(cx.listener(|this, checked: &bool, _, cx| {
                                    this.enabled = *checked;
                                    cx.notify();
                                })),
                        ),
                    ),
            )
    }
}

/// 合并取值的表单（对话框内容）：选一个保留的取值，并列出影响范围。
struct MergeForm {
    type_code: String,
    from: DictItem,
    target: Entity<SelectState<Vec<String>>>,
    /// 可以作为保留项的取值名称，和下拉一一对应。
    candidates: Vec<DictItem>,
}

impl MergeForm {
    fn new(
        type_code: &str,
        from: DictItem,
        candidates: Vec<DictItem>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let names: Vec<String> = candidates.iter().map(|item| item.name.clone()).collect();
        let first = (!names.is_empty()).then(|| IndexPath::new(0));
        let target = cx.new(|cx| SelectState::new(names, first, window, cx));
        Self {
            type_code: type_code.to_string(),
            from,
            target,
            candidates,
        }
    }

    /// 选中的保留项；没有可选项或还没选时是 `None`。
    fn target(&self, cx: &App) -> Option<&DictItem> {
        let name = self.target.read(cx).selected_value()?;
        self.candidates.iter().find(|item| &item.name == name)
    }
}

impl Render for MergeForm {
    fn render(&mut self, _: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        let count = self.from.reference_count;
        div()
            .id("dict-merge-form")
            .test_support()
            .v_flex()
            .gap_4()
            .py_2()
            .child(
                Form::new().child(
                    field()
                        .label(format!("把「{}」合并到", self.from.name))
                        .child(div().w(px(320.)).child(Select::new(&self.target).h(CONTROL_HEIGHT))),
                ),
            )
            .child(
                div()
                    .text_sm()
                    .v_flex()
                    .gap_1()
                    .child(format!(
                        "库里有 {count} 条数据用的是「{}」；确认后这些数据全部改用选中的取值，「{}」改为停用。",
                        self.from.name, self.from.name
                    ))
                    .child("合并之前程序会自动把数据备份一份；这一步在界面上撤不回来，要恢复请到「备份与恢复」。"),
            )
    }
}

/// 数据字典页。
pub struct DictionaryPage {
    service: Arc<HrService>,
    hub: Entity<DataHub>,
    types: Vec<DictType>,
    /// 左侧当前显示的字典类型：搜索框为空时是全部，否则是名称包含关键字的那些。
    shown_types: Vec<DictType>,
    selected_code: String,
    /// 取值表里选中的那一行的编码。
    selected_item: Option<String>,
    load_error: Option<String>,
    /// 每种字典有几个取值，左侧列表的名称后面显示。
    counts: HashMap<String, usize>,
    table: Entity<TableState<DictItemDelegate>>,
    search: Entity<InputState>,
    item_form: Option<Entity<ItemForm>>,
    merge_form: Option<Entity<MergeForm>>,
}

impl DictionaryPage {
    pub fn new(
        service: Arc<HrService>,
        hub: &Entity<DataHub>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let selected_code = String::new();
        let table = cx.new(|cx| {
            TableState::new(DictItemDelegate::new(Vec::new()), window, cx)
                .row_selectable(true)
                .cell_selectable(false)
                .col_selectable(false)
        });
        // 点表格的一行 → 记住选中的取值；拖完列边界 → 记住新的宽度
        cx.subscribe_in(&table, window, |this, _, event: &TableEvent, _, cx| {
            this.on_table_event(event, cx);
        })
        .detach();
        let search = cx.new(|cx| InputState::new(window, cx).placeholder("搜索字典"));
        cx.subscribe_in(&search, window, |this, _, event: &InputEvent, _, cx| {
            if let InputEvent::Change = event {
                this.apply_search(cx);
            }
        })
        .detach();
        // 别的页面改了字典（导入时自动新增取值……），这里跟着更新
        cx.observe(hub, |this, _, cx| this.reload(cx)).detach();

        let mut page = Self {
            service,
            hub: hub.clone(),
            types: Vec::new(),
            shown_types: Vec::new(),
            selected_code,
            selected_item: None,
            load_error: None,
            counts: HashMap::new(),
            table,
            search,
            item_form: None,
            merge_form: None,
        };
        page.reload(cx);
        page
    }

    /// 当前选中的字典编码（界面测试用）。
    pub fn selected_code(&self) -> &str {
        &self.selected_code
    }

    /// 左侧当前显示的字典类型（界面测试用）。
    pub fn shown_types(&self) -> &[DictType] {
        &self.shown_types
    }

    /// 右侧取值表里的全部取值（界面测试用）。
    pub fn visible_items<'a>(&self, cx: &'a App) -> &'a [DictItem] {
        &self.table.read(cx).delegate().items
    }

    /// 此刻打开的新增/修改取值表单（界面测试用）。
    pub fn item_form(&self) -> Option<&Entity<ItemForm>> {
        self.item_form.as_ref()
    }

    /// 取值表此刻各列的宽度（界面测试用）。
    pub fn column_widths(&self, cx: &App) -> Vec<gpui_kit::Pixels> {
        let table = self.table.read(cx);
        (0..COLUMNS.len())
            .map(|ix| table.col_width(ix).expect("每一列都有宽度"))
            .collect()
    }

    fn on_table_event(&mut self, event: &TableEvent, cx: &mut Context<Self>) {
        match event {
            TableEvent::SelectRow(row_ix) => {
                self.selected_item = self
                    .table
                    .read(cx)
                    .delegate()
                    .items
                    .get(*row_ix)
                    .map(|item| item.code.clone());
                cx.notify();
            }
            // 使用者拖完了列边界：记住新的宽度，之后窗口变宽变窄都按它来分配
            TableEvent::ColumnWidthsChanged(widths) => {
                table_fit::after_column_resize(&self.table, widths, cx);
            }
            _ => {}
        }
    }

    /// 重新取数：字典类型、每种字典的取值数、搜索框的过滤、当前字典的取值。
    fn reload(&mut self, cx: &mut Context<Self>) {
        let loaded = self.service.dictionary_types().and_then(|types| {
            // 左侧列表名称后面的数字：每种字典各取一次（字典只有二十来种，数量很小）
            let mut counts = HashMap::new();
            for dict_type in &types {
                counts.insert(
                    dict_type.code.clone(),
                    self.service.dictionary_items(&dict_type.code)?.len(),
                );
            }
            // 还没有选中任何字典（第一次进来）时选第一种
            if self.selected_code.is_empty()
                && let Some(first) = types.first()
            {
                self.selected_code = first.code.clone();
            }
            let items = self.service.dictionary_items(&self.selected_code)?;
            Ok((types, counts, items))
        });
        match loaded {
            Ok((types, counts, items)) => {
                self.load_error = None;
                self.types = types;
                self.counts = counts;
                self.set_items(items, cx);
            }
            Err(error) => self.load_error = Some(error.to_string()),
        }
        let keyword = self.search.read(cx).value().trim().to_lowercase();
        self.shown_types = self
            .types
            .iter()
            .filter(|dict_type| dict_type.name.to_lowercase().contains(&keyword))
            .cloned()
            .collect();
        cx.notify();
    }

    fn set_items(&mut self, items: Vec<DictItem>, cx: &mut Context<Self>) {
        // 选中的那一行在新的取值里已经没有（被合并掉）时就取消选中
        if self
            .selected_item
            .as_ref()
            .is_some_and(|code| items.iter().all(|item| &item.code != code))
        {
            self.selected_item = None;
        }
        self.table.update(cx, |table, cx| {
            table.delegate_mut().items = items;
            table.refresh(cx);
        });
    }

    /// 切换到一种字典（点左侧列表、界面测试用）。
    pub fn select(&mut self, code: &str, cx: &mut Context<Self>) {
        if self.selected_code == code {
            return;
        }
        self.selected_code = code.to_string();
        self.selected_item = None;
        self.reload(cx);
    }

    /// 按搜索框的关键字过滤左侧的字典类型。
    fn apply_search(&mut self, cx: &mut Context<Self>) {
        let keyword = self.search.read(cx).value().trim().to_lowercase();
        self.shown_types = self
            .types
            .iter()
            .filter(|dict_type| dict_type.name.to_lowercase().contains(&keyword))
            .cloned()
            .collect();
        cx.notify();
    }

    // --- 取值维护 -----------------------------------------------------------

    /// 当前选中的字典类型。
    fn selected_type(&self) -> Option<&DictType> {
        self.types
            .iter()
            .find(|dict_type| dict_type.code == self.selected_code)
    }

    /// 当前选中的取值。
    fn selected_item(&self, cx: &App) -> Option<DictItem> {
        let code = self.selected_item.as_deref()?;
        self.table
            .read(cx)
            .delegate()
            .items
            .iter()
            .find(|item| item.code == code)
            .cloned()
    }

    /// 打开"新增取值"的对话框（界面测试也直接调它）。
    pub fn open_add(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(kind) = self.selected_type() else {
            return;
        };
        if kind.group.read_only() {
            support::warn("系统内置的字典只读，不能新增取值", window, cx);
            return;
        }
        self.open_item_form(None, window, cx);
    }

    /// 打开"修改取值"的对话框。
    pub fn open_edit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(item) = self.selected_item(cx) else {
            support::warn("请先在取值表里单击要修改的那一行", window, cx);
            return;
        };
        self.open_item_form(Some(item), window, cx);
    }

    fn open_item_form(
        &mut self,
        original: Option<DictItem>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (type_code, type_name) = self.selected_type().map_or_else(
            || (String::new(), String::new()),
            |kind| (kind.code.clone(), kind.name.clone()),
        );
        let title = if original.is_none() {
            "新增取值"
        } else {
            "修改取值"
        };
        let form = cx.new(|cx| ItemForm::new(original, &type_code, &type_name, window, cx));
        let page = cx.entity();
        let form_for_save = form.clone();
        form_dialog(
            title,
            px(560.),
            &form,
            ("dict-item-save", "保存", false),
            move |window, cx| {
                page.update(cx, |page, cx| page.save_item(&form_for_save, window, cx));
            },
            window,
            cx,
        );
        self.item_form = Some(form);
    }

    fn save_item(&mut self, form: &Entity<ItemForm>, window: &mut Window, cx: &mut Context<Self>) {
        let mut item = form.read(cx).item(cx);
        if item.name.is_empty() {
            form.update(cx, |form, cx| {
                form.name_error = Some("请填写取值名称".to_string());
                cx.notify();
            });
            return;
        }
        match self.service.save_dict_item(&mut item) {
            Ok(creating) => {
                window.close_dialog(cx);
                self.item_form = None;
                self.after_change(cx);
                success(
                    if creating {
                        format!("已新增取值「{}」", item.name)
                    } else {
                        format!("已修改取值「{}」", item.name)
                    },
                    window,
                    cx,
                );
            }
            Err(error) => support::failure(error.to_string(), window, cx),
        }
    }

    /// 打开"合并取值"的对话框。
    pub fn open_merge(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(from) = self.selected_item(cx) else {
            support::warn("请先在取值表里单击要合并掉的那一行", window, cx);
            return;
        };
        if from.builtin {
            support::warn(
                "程序要用到的取值只能作为保留的那一个，不能被合并掉",
                window,
                cx,
            );
            return;
        }
        let candidates: Vec<DictItem> = self
            .table
            .read(cx)
            .delegate()
            .items
            .iter()
            .filter(|item| item.code != from.code)
            .cloned()
            .collect();
        if candidates.is_empty() {
            support::warn("这种字典里没有别的取值可以合并过去", window, cx);
            return;
        }
        let type_code = from.type_code.clone();
        let form = cx.new(|cx| MergeForm::new(&type_code, from, candidates, window, cx));
        let page = cx.entity();
        let form_for_merge = form.clone();
        form_dialog(
            "合并重复的取值",
            px(560.),
            &form,
            ("dict-merge-confirm", "确认合并", true),
            move |window, cx| {
                page.update(cx, |page, cx| page.merge(&form_for_merge, window, cx));
            },
            window,
            cx,
        );
        self.merge_form = Some(form);
    }

    fn merge(&mut self, form: &Entity<MergeForm>, window: &mut Window, cx: &mut Context<Self>) {
        let Some(target) = form.read(cx).target(cx).cloned() else {
            support::warn("请选择要合并到哪个取值", window, cx);
            return;
        };
        let form_ref = form.read(cx);
        let (type_code, from_code, from_name) = (
            form_ref.type_code.clone(),
            form_ref.from.code.clone(),
            form_ref.from.name.clone(),
        );
        match self
            .service
            .merge_dict_item(&type_code, &from_code, &target.code)
        {
            Ok(rewritten) => {
                window.close_dialog(cx);
                self.merge_form = None;
                self.after_change(cx);
                success(
                    format!(
                        "已把「{from_name}」合并到「{}」，改写了 {rewritten} 条数据",
                        target.name
                    ),
                    window,
                    cx,
                );
            }
            Err(error) => support::failure(error.to_string(), window, cx),
        }
    }

    /// 改了数据之后：登记变更、自己马上重新取数。
    fn after_change(&mut self, cx: &mut Context<Self>) {
        self.hub.update(cx, |hub, cx| hub.touch(cx));
        self.reload(cx);
    }

    // --- 渲染 ---------------------------------------------------------------

    /// 左侧卡片：搜索框 + 按分组的字典类型。
    fn render_type_list(&self, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme().clone();
        let mut list = div().v_flex();
        for group in GROUPS {
            let types: Vec<&DictType> = self
                .shown_types
                .iter()
                .filter(|dict_type| dict_type.group == group)
                .collect();
            if types.is_empty() {
                continue;
            }
            list = list.child(
                div()
                    .id(ElementId::from(format!("dict-group-{}", group.label())))
                    .flex_shrink_0()
                    .h_flex()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .h(px(28.))
                    .px_3()
                    .mt_1()
                    .text_xs()
                    .font_medium()
                    .text_color(theme.muted_foreground)
                    .child(group.label().to_string())
                    .child(
                        div()
                            .h_flex()
                            .items_center()
                            .gap_1()
                            .text_xs()
                            .child(format!("{} 个", types.len()))
                            .when(group.read_only(), |this| {
                                this.child(Tag::secondary().child("只读"))
                            }),
                    ),
            );
            for dict_type in types {
                list = list.child(self.render_type_row(dict_type, cx));
            }
        }
        if self.shown_types.is_empty() {
            list = list.child(muted_note("没有名称包含该关键字的字典。", &theme));
        }

        widgets::card(cx)
            .w(SIDE_WIDTH)
            .flex_shrink_0()
            .h_full()
            .child(
                div().p_3().flex_shrink_0().child(
                    standard_input(&self.search)
                        .id("dictionary-search")
                        .prefix(Icon::new(IconName::Search)),
                ),
            )
            // 带滚动条的滚动容器（普通 overflow_y_scroll 不画滚动条）。
            // 登记测试用的编号放在外面这层定高容器上（组件库的包装器不登记）。
            .child(
                div()
                    .id("dictionary-type-list")
                    .test_support()
                    .flex_1()
                    .min_h_0()
                    .p_2()
                    .child(list.overflow_y_scrollbar()),
            )
            .into_any_element()
    }

    fn render_type_row(&self, dict_type: &DictType, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme().clone();
        let active = dict_type.code == self.selected_code;
        let code = dict_type.code.clone();
        let count = self.counts.get(&code).copied().unwrap_or(0);
        // 字典行在滚动容器里，禁止收缩（否则内容一多就被压扁塞进一屏）
        div()
            .id(ElementId::from(format!("dict-{}", dict_type.code)))
            .flex_shrink_0()
            .test_support()
            .h_flex()
            .items_center()
            .justify_between()
            .gap_2()
            .h(px(34.))
            .px_3()
            .rounded(theme.radius)
            .cursor_pointer()
            .text_sm()
            .when(active, |this| {
                this.bg(theme.accent)
                    .text_color(theme.accent_foreground)
                    .font_semibold()
            })
            .when(!active, |this| {
                this.hover(|this| this.bg(theme.muted))
                    .text_color(theme.foreground)
            })
            .child(dict_type.name.clone())
            .child(div().text_xs().opacity(0.75).child(count.to_string()))
            .on_click(cx.listener(move |this, _, _, cx| this.select(&code, cx)))
            .into_any_element()
    }

    /// 右侧卡片：选中字典的取值表和操作按钮。
    fn render_items_card(&self, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme().clone();
        let Some(selected) = self.selected_type() else {
            return widgets::card(cx)
                .flex_1()
                .child(muted_note("请在左侧选择一种字典。", &theme))
                .into_any_element();
        };
        let count = self.table.read(cx).delegate().items.len();
        let subtitle = format!("共 {count} 个取值");
        let read_only = selected.group.read_only();
        let selected_item = self.selected_item(cx);
        let nothing_selected = selected_item.is_none();
        // 程序要用到的取值只能保留，不能被合并掉
        let mergeable = selected_item.as_ref().is_some_and(|item| !item.builtin);
        let actions = div()
            .h_flex()
            .items_center()
            .gap_2()
            .flex_shrink_0()
            .child(
                standard_button("dict-item-add")
                    .primary()
                    .label("新增取值")
                    .disabled(read_only)
                    .when(read_only, |button| button.tooltip("系统内置的字典只读"))
                    .on_click(cx.listener(|this, _, window, cx| this.open_add(window, cx))),
            )
            .child(
                standard_button("dict-item-edit")
                    .label("修改")
                    .disabled(read_only || nothing_selected)
                    .on_click(cx.listener(|this, _, window, cx| this.open_edit(window, cx))),
            )
            .child(
                standard_button("dict-item-merge")
                    .label("合并…")
                    .disabled(read_only || !mergeable)
                    .tooltip("重复的取值合并成一个，用到的数据一起改写")
                    .on_click(cx.listener(|this, _, window, cx| this.open_merge(window, cx))),
            );

        widgets::card(cx)
            .flex_1()
            .min_w_0()
            .h_full()
            .child(widgets::card_header_actions(
                selected.name.clone(),
                Some(subtitle.into()),
                actions,
                cx,
            ))
            // 用途是一整句话，接在标题后面读不成句（"……编码固定。· 共 5 个取值"），单独占一行
            .child(
                div()
                    .px_4()
                    .pb_3()
                    .child(muted_note(&selected.usage, &theme)),
            )
            .when_some(self.load_error.clone(), |card, error| {
                card.child(widgets::error_banner(&error, cx))
            })
            .child(
                // 列宽跟着表格的实际宽度伸缩，窗口变宽时各列铺满卡片
                table_fit::host(&self.table, &cx.entity()).child(
                    DataTable::new(&self.table)
                        .bordered(false)
                        .with_size(ROW_HEIGHT)
                        .header_row_height(HEADER_ROW_HEIGHT),
                ),
            )
            .into_any_element()
    }
}

/// 一段次要色的说明文字。
fn muted_note(text: &str, theme: &gpui_kit::component::Theme) -> AnyElement {
    div()
        .text_sm()
        .text_color(theme.muted_foreground)
        .child(text.to_string())
        .into_any_element()
}

impl Render for DictionaryPage {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .v_flex()
            .size_full()
            .gap_4()
            .child(widgets::page_header(
                "数据字典",
                "各类取值只在这里维护一处，所有下拉和报表都引用它。不用的取值停用，重复的取值合并。",
                cx,
            ))
            .child(
                // h_flex 默认把子元素纵向居中而不是撑满，两张卡片要自己要满高度
                div()
                    .h_flex()
                    .flex_1()
                    .min_h_0()
                    .min_w_0()
                    .gap_3()
                    .child(self.render_type_list(cx))
                    .child(self.render_items_card(cx)),
            )
    }
}
