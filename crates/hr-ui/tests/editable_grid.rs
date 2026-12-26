//! 可编辑表格组件（二期 WP22）的无头界面测试：不开真实窗口，驱动真实的组件。
//!
//! 七条验收用例对应总纲 WP22（界面分册 6.2）：列声明与渲染、只读列进不了编辑、Tab／Enter／方向键的落点、
//! 整块粘贴的落点、每批改动的回调、无障碍编号、放进一期 `table_fit::host` 里有真正的高度。
//! 另外把小验证踩过的坑逐条钉住（`docs/phase2-dev/grid-spike.md` 第三、五、九节）：Esc 要在编辑框外面套一层
//! 才接得住、点只读格输入框不失焦所以保存靠"外面按下"、编辑中的格滚出视野即确认、不在编辑时 Tab 交还根节点、
//! 合计行和列对齐。
//!
//! 这里的测试页 [`Harness`] 扮演"页面 + 服务层"：收到 `Commit` 就写进自己那份内存数据、把新行交回组件并回话
//! "收下了"；`reject_with` 设了原因时回"拦下了"。数据全是编造的（"某一"到"某三十"、`S0001` 起的工号）。
//!
//! 注意：组件事件（回车、双击、失焦）的订阅回调要等当前界面事务结束才触发，所以"触发"和"断言"分开
//! （见 [`press`]、[`act`]、[`look`]）。"一行放得下""字有没有被截断"这类结论这里下不了，靠真实窗口截图。

#![cfg(windows)]

use gpui_kit::base::TestSupportExt as _;
use gpui_kit::component::StyledExt as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::test::TestWindowExt;
use gpui_kit::{
    AnyWindowHandle, App, AppContext, ClipboardItem, Context, ElementId, Entity,
    InteractiveElement, IntoElement, ParentElement, Pixels, Render, Styled, TestAppContext,
    VisualTestContext, WeakEntity, Window, div, px, size,
};
use hr_ui::editable_grid::{
    CellLook, CellPaint, EditableGrid, GridCell, GridChange, GridColumn, GridEvent, GridRow,
    PaintCell, TotalCell, cell_input_id,
};

/// 元素编号的前缀（工资表页面用 "pay"，这里另起一个）。
const PREFIX: &str = "test";
/// 行数。
const ROWS: usize = 30;
/// 最后一行的行号、最后一列的列号。
const LAST_ROW: usize = ROWS - 1;
const LAST_COL: usize = 12;

// 列号。前三列固定、只读；中间夹着只读的公式列；其余可编辑。
const COL_NO: usize = 0;
const COL_NAME: usize = 1;
const COL_DEPARTMENT: usize = 2;
const COL_ANNUAL: usize = 3;
const COL_ATTENDANCE: usize = 4;
const COL_VILLAGE: usize = 5;
const COL_GROSS_PAY: usize = 6;
const COL_PENSION: usize = 7;
const COL_UNEMPLOYMENT: usize = 8;
const COL_MEDICAL: usize = 9;
const COL_HOUSING_FUND: usize = 10;
const COL_NET_PAY: usize = 11;
const COL_REMARK: usize = 12;
/// 固定在左边的列数。
const FIXED_COLUMNS: usize = 3;

/// 表头 36px 加两行 44px：表格至少要有这么高才算给数据行留了地方。
const MIN_TABLE_HEIGHT: f32 = 36. + 2. * 44.;

/// 13 列，基准宽度合计约 1750px，比 1366 的窗口宽：这张表始终横向滚动。
fn columns() -> Vec<GridColumn> {
    vec![
        GridColumn::new("employee_no", "工号", 92.)
            .fixed_left()
            .mono(),
        GridColumn::new("name", "姓名", 80.).fixed_left(),
        GridColumn::new("department", "部门名称", 110.).fixed_left(),
        GridColumn::right("annual_salary", "年度薪酬", 120.),
        GridColumn::right("attendance_deduction", "考勤扣款", 120.).editable(),
        GridColumn::right("village_allowance", "驻村补贴", 120.).editable(),
        GridColumn::right("gross_pay", "应发工资", 120.),
        GridColumn::right("social_pension", "代扣养老", 140.).editable(),
        GridColumn::right("social_unemployment", "代扣失业", 120.).editable(),
        GridColumn::right("social_medical", "代扣医疗基本险", 140.).editable(),
        GridColumn::right("social_hpf", "代缴公积金", 140.).editable(),
        GridColumn::right("net_pay", "实发工资", 130.),
        GridColumn::new("remark", "备注", 200.).editable(),
    ]
}

/// 编造的部门，轮着用。
const DEPARTMENTS: [&str; 4] = ["综合办公室", "财务科", "生产一车间", "供销部"];

/// 1 到 99 的中文写法："一"到"九十九"。
fn chinese_number(n: usize) -> String {
    const DIGITS: [&str; 10] = ["零", "一", "二", "三", "四", "五", "六", "七", "八", "九"];
    let (tens, ones) = (n / 10, n % 10);
    match (tens, ones) {
        (0, _) => DIGITS[ones].to_string(),
        (1, 0) => "十".to_string(),
        (1, _) => format!("十{}", DIGITS[ones]),
        (_, 0) => format!("{}十", DIGITS[tens]),
        (_, _) => format!("{}十{}", DIGITS[tens], DIGITS[ones]),
    }
}

/// 编造的示例数据：工号 `S0001` 起、姓名"某一"到"某三十"，金额随意（全是整数"分"算出来的）。
fn sample_stored() -> Vec<Vec<String>> {
    (1..=ROWS)
        .map(|n| {
            let row = n as i64;
            let fixed = 8_000_000 + row * 13_750;
            let advance = fixed / 4;
            let attendance = if n.is_multiple_of(5) { row * 1_250 } else { 0 };
            let village = if n.is_multiple_of(3) { 30_000 } else { 0 };
            let gross = fixed + advance - attendance + village;
            let pension = fixed * 8 / 100;
            let unemployment = fixed / 200;
            let medical = fixed * 2 / 100;
            let housing_fund = fixed * 12 / 100;
            let net = gross - pension - unemployment - medical - housing_fund;
            // 编造的金额文字，不带千分位
            let plain = |cents: i64| {
                let sign = if cents < 0 { "-" } else { "" };
                let absolute = cents.unsigned_abs();
                format!("{sign}{}.{:02}", absolute / 100, absolute % 100)
            };
            vec![
                format!("S{n:04}"),
                format!("某{}", chinese_number(n)),
                DEPARTMENTS[(n - 1) % DEPARTMENTS.len()].to_string(),
                plain(12_000_000 + row * 3_000_000),
                plain(attendance),
                plain(village),
                plain(gross),
                plain(pension),
                plain(unemployment),
                plain(medical),
                plain(housing_fund),
                plain(net),
                if n.is_multiple_of(9) {
                    "补发上月差额".to_string()
                } else {
                    String::new()
                },
            ]
        })
        .collect()
}

/// 下一个月的数据：可编辑的格全换了值，只读的格照旧——用来试"正在编辑的那一格切月份"（界面分册 2.1.4、6.4）。
fn next_month_stored() -> Vec<Vec<String>> {
    sample_stored()
        .into_iter()
        .map(|row| {
            row.into_iter()
                .enumerate()
                .map(|(col, text)| match col {
                    COL_ATTENDANCE => "1.11".to_string(),
                    COL_VILLAGE => "2.22".to_string(),
                    COL_PENSION | COL_UNEMPLOYMENT | COL_MEDICAL => "3.33".to_string(),
                    COL_HOUSING_FUND => "4.44".to_string(),
                    COL_REMARK => "次月".to_string(),
                    _ => text,
                })
                .collect()
        })
        .collect()
}

/// 把内存里的数据交成组件要的行：可编辑的列带着原文，只读的列只有显示的文字。
/// 整行变灰的人（本月不计发）在可编辑的列上也不带原文——页面就这样告诉组件"这一格只读"。
fn rows_from(stored: &[Vec<String>], dimmed: &[bool]) -> Vec<GridRow> {
    let columns = columns();
    stored
        .iter()
        .zip(dimmed)
        .map(|(row, &dimmed)| GridRow {
            cells: row
                .iter()
                .enumerate()
                .map(|(col, text)| {
                    let cell = if columns[col].editable && !dimmed {
                        GridCell::editable(text.clone(), text.clone())
                    } else {
                        GridCell::text(text.clone())
                    };
                    // 实发为负的格红字：示例里没有负数，这里只为覆盖这种样子
                    if text.starts_with('-') {
                        cell.look(CellLook::Danger)
                    } else {
                        cell
                    }
                })
                .collect(),
            dimmed,
        })
        .collect()
}

/// 测试页替姓名那一格自己画的回调：一个文字按钮，点了把行号记进测试页；别的列返回 `None`、照默认画法。
fn painted_names(page: WeakEntity<Harness>) -> PaintCell {
    std::sync::Arc::new(move |paint: &CellPaint<'_>| {
        let page = page.clone();
        let row = paint.row;
        (paint.col == COL_NAME).then(|| {
            Button::new(ElementId::from(("painted-name", row)))
                .ghost()
                .label(paint.cell.display.clone())
                .on_click(move |_, _, cx| {
                    if let Some(page) = page.upgrade() {
                        page.update(cx, |page, _| page.painted_clicks.push(row));
                    }
                })
                .into_any_element()
        })
    })
}

/// 测试页：扮演"页面 + 服务层"。
struct Harness {
    grid: Entity<EditableGrid>,
    /// 每格的原文，行优先——相当于服务层里的数。
    stored: Vec<Vec<String>>,
    /// 哪些行整行变灰、不能编辑（本月不计发的人）。
    dimmed: Vec<bool>,
    /// 收到的全部事件。
    events: Vec<GridEvent>,
    /// 设了原因时，每一批 `Commit` 都回"拦下了"（模拟服务层校验不过）。
    reject_with: Option<String>,
    /// 设了它，`Commit` 只记下来、先不回话（模拟页面还没裁定）。
    hold_commits: bool,
    /// 页面自己画的那些姓名按钮被点了几次、各是哪一行。
    painted_clicks: Vec<usize>,
}

impl Harness {
    fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let grid = cx.new(|cx| EditableGrid::new(columns(), PREFIX, window, cx));
        let harness = Self {
            grid,
            stored: sample_stored(),
            dimmed: vec![false; ROWS],
            events: Vec::new(),
            reject_with: None,
            hold_commits: false,
            painted_clicks: Vec::new(),
        };
        cx.subscribe_in(&harness.grid, window, |this, _, event, window, cx| {
            this.on_grid_event(event, window, cx)
        })
        .detach();
        let rows = rows_from(&harness.stored, &harness.dimmed);
        harness.grid.update(cx, |grid, cx| grid.set_rows(rows, cx));
        harness
    }

    /// 组件发来的事件。`Commit` 当场回话：收下就写进内存数据、把新行交回去；拦下就告诉组件。
    fn on_grid_event(&mut self, event: &GridEvent, window: &mut Window, cx: &mut Context<Self>) {
        self.events.push(event.clone());
        if self.hold_commits {
            return;
        }
        if let GridEvent::Commit(_) = event
            && let Some(reason) = self.reject_with.clone()
        {
            self.grid
                .update(cx, |grid, cx| grid.commit_rejected(reason, cx));
        } else if let GridEvent::Commit(changes) = event {
            self.write(changes);
            self.push_rows(cx);
            self.grid
                .update(cx, |grid, cx| grid.commit_accepted(window, cx));
        }
        cx.notify();
    }

    /// 让组件把姓名那一格交给页面自己画（一个文字按钮，点了记下是哪一行）。
    fn enable_name_painter(&mut self, cx: &mut Context<Self>) {
        let page = cx.weak_entity();
        self.grid.update(cx, |grid, cx| {
            grid.set_painter(Some(painted_names(page)), cx)
        });
    }

    /// 把一批改动写进内存数据（相当于服务层的 `set_entries`）。
    fn write(&mut self, changes: &[GridChange]) {
        for change in changes {
            self.stored[change.row][change.col] = change.text.clone();
        }
    }

    fn push_rows(&self, cx: &mut Context<Self>) {
        let rows = rows_from(&self.stored, &self.dimmed);
        self.grid.update(cx, |grid, cx| grid.set_rows(rows, cx));
    }

    /// 模拟使用者在粘贴预览里点了"确认写入"：整块写进去，交回新行，光标回表格。
    fn confirm_paste(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(GridEvent::Paste { plan, .. }) = self.events.last().cloned() else {
            panic!("最后一个事件应是 Paste：{:?}", self.events.last());
        };
        self.write(&plan.cells);
        self.push_rows(cx);
        self.grid
            .update(cx, |grid, cx| grid.focus_table(window, cx));
    }

    /// 合计行的内容：第一格写行数，其余各列写一个固定的字。交给组件画在表格下面。
    fn show_totals(&self, cx: &mut Context<Self>) {
        let totals: Vec<TotalCell> = (0..=LAST_COL)
            .map(|col| TotalCell {
                col,
                text: if col == COL_NO {
                    format!("共 {} 人", self.stored.len())
                } else {
                    "合计".to_string()
                },
                danger: false,
            })
            .collect();
        self.grid
            .update(cx, |grid, cx| grid.set_totals(Some(totals), cx));
    }
}

impl Render for Harness {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .id("page-root")
            .test_support()
            .size_full()
            .v_flex()
            .p_4()
            // 页面上表格前面还有别的东西：标题行和一个拿得到焦点的按钮（Tab 的焦点遍历要有去处才看得出焦点走了）
            .child(
                div()
                    .id("page-title")
                    .test_support()
                    .flex_shrink_0()
                    .pb_3()
                    .h_flex()
                    .child("工资表（测试页）")
                    .child(Button::new("page-button").ghost().label("页面上的一个按钮")),
            )
            // 放表格的卡片：flex_1 + min_h_0，表格直接放在里面，外面不再套块容器
            .child(
                div()
                    .id("page-card")
                    .test_support()
                    .flex_1()
                    .min_h_0()
                    .v_flex()
                    .child(self.grid.clone()),
            )
            // 表格后面还有状态行
            .child(
                div()
                    .id("page-status")
                    .test_support()
                    .flex_shrink_0()
                    .pt_2()
                    .child("双击白底的格修改"),
            )
    }
}

// ---------------------------------------------------------------------------
// 工具
// ---------------------------------------------------------------------------

/// 组件库给第 (行, 列) 格的编号（gpui-component 1.0.0 `src/table/state.rs`）。
fn cell_id(row: usize, col: usize) -> ElementId {
    let row = u32::try_from(row).expect("行号太大");
    let col = u32::try_from(col).expect("列号太大");
    ElementId::from(("table-cell", (u64::from(row) << 32) | u64::from(col)))
}

/// 组件库给第 `col` 列表头的编号。
fn header_id(col: usize) -> ElementId {
    ElementId::from(("col-header", col))
}

/// 合计行里第 `col` 列那一格的编号。
fn total_id(col: usize) -> ElementId {
    ElementId::from(format!("{PREFIX}-total-{col}"))
}

/// 打开一个 1366 × 768 的无头窗口，挂上测试页。
fn open(cx: &mut TestAppContext) -> (AnyWindowHandle, Entity<Harness>) {
    cx.update(hr_ui::init);
    let mut page = None;
    let window = cx.open_window(size(px(1366.), px(768.)), |window, cx| {
        let view = cx.new(|cx| Harness::new(window, cx));
        page = Some(view.clone());
        gpui_kit::base::Root::new(view, window, cx)
    });
    (window.into(), page.expect("the window ran its builder"))
}

/// 画几帧：列宽、滚动、对话框这些要几帧才稳。
fn settle(window: &mut Window, cx: &mut App) {
    for _ in 0..5 {
        window.render_frame(cx);
    }
}

/// 让测试页做一件事，然后画几帧。
fn act(
    page: &Entity<Harness>,
    window: AnyWindowHandle,
    cx: &mut TestAppContext,
    action: impl FnOnce(&mut Harness, &mut Window, &mut Context<Harness>),
) {
    cx.update_window(window, |_, window, cx| {
        page.update(cx, |page, cx| action(page, window, cx));
        settle(window, cx);
    })
    .expect("窗口还在");
}

/// 读窗口里的东西（先画几帧）。
fn look<R>(
    window: AnyWindowHandle,
    cx: &mut TestAppContext,
    read: impl FnOnce(&mut Window, &mut App) -> R,
) -> R {
    cx.update_window(window, |_, window, cx| {
        settle(window, cx);
        read(window, cx)
    })
    .expect("窗口还在")
}

/// 按一个键：和真人按键走同一条路（按键绑定、动作派发）。
fn press(window: AnyWindowHandle, cx: &mut TestAppContext, key: &str) {
    cx.update_window(window, |_, window, cx| window.press(key, cx))
        .expect("窗口还在");
    // 事件回调要等事务结束才到：把排到后面的跑完，再画几帧把结果摆出来
    cx.executor().run_until_parked();
    look(window, cx, settle);
}

/// 第 `cell` 格在内存数据里的原文（相当于服务层里的数）。
fn value(
    page: &Entity<Harness>,
    window: AnyWindowHandle,
    cx: &mut TestAppContext,
    cell: (usize, usize),
) -> String {
    look(window, cx, |_, cx| {
        page.read(cx).stored[cell.0][cell.1].clone()
    })
}

/// 正在编辑的格。
fn editing(
    page: &Entity<Harness>,
    window: AnyWindowHandle,
    cx: &mut TestAppContext,
) -> Option<(usize, usize)> {
    look(window, cx, |_, cx| {
        let page = page.read(cx);
        page.grid.read(cx).editing_cell(cx)
    })
}

/// 收到的事件。
fn events(
    page: &Entity<Harness>,
    window: AnyWindowHandle,
    cx: &mut TestAppContext,
) -> Vec<GridEvent> {
    look(window, cx, |_, cx| page.read(cx).events.clone())
}

/// 收到几回 `Commit`。
fn commits(events: &[GridEvent]) -> usize {
    events
        .iter()
        .filter(|event| matches!(event, GridEvent::Commit(_)))
        .count()
}

/// 横向滚了多远（像素）。
fn scroll(page: &Entity<Harness>, window: AnyWindowHandle, cx: &mut TestAppContext) -> Pixels {
    look(window, cx, |_, cx| {
        page.read(cx).grid.read(cx).horizontal_scroll(cx)
    })
}

/// 在 `look` 的闭包里用的两个读数（那里只有 `&App`）：`Commit` 的批数、横向滚了多远。
fn commit_count(page: &Entity<Harness>, cx: &App) -> usize {
    commits(&page.read(cx).events)
}

fn scrolled(page: &Entity<Harness>, cx: &App) -> Pixels {
    page.read(cx).grid.read(cx).horizontal_scroll(cx)
}

/// 往剪贴板放一段文本（和从 Excel 复制出来的一样）。
fn copy(cx: &mut TestAppContext, text: &str) {
    cx.update(|cx| cx.write_to_clipboard(ClipboardItem::new_string(text.to_string())));
}

/// 单击表格让它拿到键盘焦点（和真人按 Ctrl+V 之前先点一下表格一样）。
fn focus_table(page: &Entity<Harness>, window: AnyWindowHandle, cx: &mut TestAppContext) {
    look(window, cx, |window, cx| window.click("table", cx));
    look(window, cx, |window, cx| {
        assert!(
            page.read(cx).grid.read(cx).table_is_focused(window, cx),
            "单击之后键盘焦点应在表格上"
        );
    });
}

/// 进入某一格的编辑并填上文字（两次独立的事务，和真人"双击再打字"一样）。
fn edit(
    page: &Entity<Harness>,
    window: AnyWindowHandle,
    cx: &mut TestAppContext,
    cell: (usize, usize),
    text: &str,
) {
    act(page, window, cx, |page, window, cx| {
        page.grid
            .update(cx, |grid, cx| grid.begin_edit(cell.0, cell.1, window, cx));
    });
    act(page, window, cx, |page, window, cx| {
        page.grid
            .update(cx, |grid, cx| grid.set_editing_value(text, window, cx));
    });
}

/// 在测试页上调组件的方法。
fn with_grid<R>(
    page: &Entity<Harness>,
    window: AnyWindowHandle,
    cx: &mut TestAppContext,
    call: impl FnOnce(&mut EditableGrid, &mut Window, &mut Context<EditableGrid>) -> R,
) -> R {
    let mut result = None;
    act(page, window, cx, |page, window, cx| {
        result = Some(page.grid.update(cx, |grid, cx| call(grid, window, cx)));
    });
    result.expect("调过一次")
}

/// 改测试页自己的设置（拒绝每一批改动、画合计行、把某几行变灰）。
fn configure(
    page: &Entity<Harness>,
    window: AnyWindowHandle,
    cx: &mut TestAppContext,
    change: impl FnOnce(&mut Harness, &mut Window, &mut Context<Harness>),
) {
    act(page, window, cx, |page, window, cx| {
        change(page, window, cx)
    });
}

// ---------------------------------------------------------------------------
// 验收：列声明与渲染
// ---------------------------------------------------------------------------

/// 列照声明画出来：表头按声明的顺序排、读屏名称就是列名；宽度是基准宽度（这张表比窗口宽，不铺满）；
/// 可编辑的列选得中，只读的列选不中。
#[gpui_kit::test]
fn columns_render_according_to_their_declaration(cx: &mut TestAppContext) {
    let (window, page) = open(cx);
    look(window, cx, |window, cx| {
        let mut previous_right: Option<Pixels> = None;
        for (col, spec) in columns().iter().enumerate() {
            let drawn = page.read(cx).grid.read(cx).column(col, cx).expect("列声明");
            assert_eq!(drawn.title, spec.title);
            assert_eq!(drawn.align, spec.align);
            assert_eq!(drawn.editable, spec.editable);
            assert_eq!(drawn.fixed, spec.fixed);
            assert_eq!(
                page.read(cx).grid.read(cx).column_width(col, cx),
                Some(px(spec.base)),
                "第 {col} 列「{}」：表格比窗口宽，列宽应保持基准宽度",
                spec.title
            );
            // 表头按顺序排；滚出视野的表头没画，只比看得见的
            let header = window.find(header_id(col));
            if header.visible() {
                let bounds = header.bounds();
                assert!(
                    previous_right.is_none_or(|right| bounds.left() >= right),
                    "表头应按列的顺序排：第 {col} 列 {bounds:?}"
                );
                assert_eq!(header.label(), Some(spec.title.as_str()));
                previous_right = Some(bounds.right());
            }
        }
        assert_eq!(
            page.read(cx).grid.read(cx).fixed_column_count(cx),
            FIXED_COLUMNS
        );
    });

    // 可编辑的列选得中；只读的格点了不改变选中
    look(window, cx, |window, cx| {
        window.click(cell_id(0, COL_ATTENDANCE), cx)
    });
    look(window, cx, |_, cx| {
        assert_eq!(
            page.read(cx).grid.read(cx).selected_cell(cx),
            Some((0, COL_ATTENDANCE))
        );
    });
    look(window, cx, |window, cx| {
        window.click(cell_id(0, COL_GROSS_PAY), cx)
    });
    look(window, cx, |_, cx| {
        assert_eq!(
            page.read(cx).grid.read(cx).selected_cell(cx),
            Some((0, COL_ATTENDANCE)),
            "点只读的格不应改变选中"
        );
    });
}

// ---------------------------------------------------------------------------
// 验收：只读列进不了编辑
// ---------------------------------------------------------------------------

/// 只读的格进不了编辑：双击没反应、程序要求编辑也不进、按回车也不进；整行不能编辑的人、整表只读的月份同理，
/// 只读的月份连粘贴也不发。
#[gpui_kit::test]
fn read_only_cells_never_enter_editing(cx: &mut TestAppContext) {
    let (window, page) = open(cx);
    // 只读列：滚动区里的公式列、档案列，和固定列各一个
    for col in [COL_GROSS_PAY, COL_ANNUAL, COL_NAME] {
        look(window, cx, |window, cx| {
            window.double_click(cell_id(0, col), cx)
        });
        look(window, cx, |window, cx| {
            assert!(
                window.try_find(cell_input_id(PREFIX, 0, col)).is_none(),
                "第 {col} 列是只读的"
            );
            assert_eq!(page.read(cx).grid.read(cx).editing_cell(cx), None);
        });
    }
    // 程序直接要求编辑只读格也不进
    assert!(!with_grid(&page, window, cx, |grid, window, cx| {
        grid.begin_edit(0, COL_GROSS_PAY, window, cx)
    }));
    // 选中只读格之后按回车：没有编辑框可确认，什么都不发生
    focus_table(&page, window, cx);
    with_grid(&page, window, cx, |grid, _, cx| {
        grid.select_cell(0, COL_NET_PAY, cx)
    });
    press(window, cx, "enter");
    assert_eq!(editing(&page, window, cx), None);
    assert_eq!(commits(&events(&page, window, cx)), 0);

    // 本月不计发的人：可编辑的列上，他的格也是只读的
    configure(&page, window, cx, |page, _, cx| {
        page.dimmed[1] = true;
        page.push_rows(cx);
    });
    look(window, cx, |window, cx| {
        window.double_click(cell_id(1, COL_ATTENDANCE), cx)
    });
    look(window, cx, |window, cx| {
        assert!(
            window
                .try_find(cell_input_id(PREFIX, 1, COL_ATTENDANCE))
                .is_none()
        );
        assert_eq!(page.read(cx).grid.read(cx).editing_cell(cx), None);
    });
    assert!(!with_grid(&page, window, cx, |grid, window, cx| {
        grid.begin_edit(1, COL_ATTENDANCE, window, cx)
    }));

    // 整表只读（已封账的月份）：双击不进、粘贴不发
    with_grid(&page, window, cx, |grid, window, cx| {
        grid.set_read_only(true, window, cx)
    });
    look(window, cx, |window, cx| {
        window.double_click(cell_id(0, COL_ATTENDANCE), cx)
    });
    look(window, cx, |_, cx| {
        assert_eq!(page.read(cx).grid.read(cx).editing_cell(cx), None)
    });
    assert!(!with_grid(&page, window, cx, |grid, window, cx| {
        grid.begin_edit(0, COL_ATTENDANCE, window, cx)
    }));
    copy(cx, "1\t2\n");
    focus_table(&page, window, cx);
    with_grid(&page, window, cx, |grid, _, cx| {
        grid.select_cell(0, COL_ATTENDANCE, cx)
    });
    press(window, cx, "ctrl-v");
    assert!(
        !events(&page, window, cx)
            .iter()
            .any(|event| matches!(event, GridEvent::Paste { .. })),
        "只读的月份不应发出粘贴"
    );
    // 回到可编辑
    with_grid(&page, window, cx, |grid, window, cx| {
        grid.set_read_only(false, window, cx)
    });
    assert!(with_grid(&page, window, cx, |grid, window, cx| {
        grid.begin_edit(0, COL_ATTENDANCE, window, cx)
    }));
}

// ---------------------------------------------------------------------------
// 验收：Tab／Enter／方向键的落点
// ---------------------------------------------------------------------------

/// Tab 确认并跳到右边下一个可编辑的格（跳过只读列），行尾转到下一行；Shift+Tab 反着走；
/// 最后一行最后一格之后结束编辑、光标回到表格。
#[gpui_kit::test]
fn tab_enter_and_arrows_land_on_the_next_editable_cell(cx: &mut TestAppContext) {
    let (window, page) = open(cx);
    let before = value(&page, window, cx, (0, COL_ATTENDANCE));
    assert_ne!(before, "1500.50");

    // Tab：考勤扣款 → 驻村补贴 → 跳过只读的应发工资到代扣养老 → 一路可编辑到公积金 → 跳过实发工资到备注
    edit(&page, window, cx, (0, COL_ATTENDANCE), "1500.50");
    press(window, cx, "tab");
    assert_eq!(
        editing(&page, window, cx),
        Some((0, COL_VILLAGE)),
        "Tab 应到驻村补贴"
    );
    assert_eq!(
        value(&page, window, cx, (0, COL_ATTENDANCE)),
        "1500.50",
        "Tab 应确认刚才的格"
    );
    for expected in [
        COL_PENSION,
        COL_UNEMPLOYMENT,
        COL_MEDICAL,
        COL_HOUSING_FUND,
        COL_REMARK,
    ] {
        press(window, cx, "tab");
        assert_eq!(
            editing(&page, window, cx),
            Some((0, expected)),
            "Tab 应到第 {expected} 列"
        );
    }
    // 行尾：转到下一行第一个可编辑的格
    press(window, cx, "tab");
    assert_eq!(
        editing(&page, window, cx),
        Some((1, COL_ATTENDANCE)),
        "行尾应转到下一行"
    );

    // Shift+Tab：从第二行第一个可编辑格往回，转到上一行最后一个可编辑格（备注）
    press(window, cx, "shift-tab");
    assert_eq!(editing(&page, window, cx), Some((0, COL_REMARK)));
    press(window, cx, "shift-tab");
    assert_eq!(editing(&page, window, cx), Some((0, COL_HOUSING_FUND)));
    // 代扣养老左边是只读的应发工资：落到驻村补贴
    with_grid(&page, window, cx, |grid, window, cx| {
        grid.cancel_edit(window, cx)
    });
    with_grid(&page, window, cx, |grid, window, cx| {
        grid.begin_edit(0, COL_PENSION, window, cx)
    });
    press(window, cx, "shift-tab");
    assert_eq!(
        editing(&page, window, cx),
        Some((0, COL_VILLAGE)),
        "Shift+Tab 应跳过只读的应发工资"
    );
    // 第一行第一个可编辑格之前：到头了，结束编辑、光标回表格
    with_grid(&page, window, cx, |grid, window, cx| {
        grid.cancel_edit(window, cx)
    });
    with_grid(&page, window, cx, |grid, window, cx| {
        grid.begin_edit(0, COL_ATTENDANCE, window, cx)
    });
    press(window, cx, "shift-tab");
    look(window, cx, |window, cx| {
        assert_eq!(page.read(cx).grid.read(cx).editing_cell(cx), None);
        assert!(page.read(cx).grid.read(cx).table_is_focused(window, cx));
    });

    // 回车：确认并到下一行同一列；最后一行按回车到底了，结束编辑
    edit(&page, window, cx, (2, COL_ATTENDANCE), "1");
    press(window, cx, "enter");
    assert_eq!(
        editing(&page, window, cx),
        Some((3, COL_ATTENDANCE)),
        "回车应到下一行同一列"
    );
    assert_eq!(value(&page, window, cx, (2, COL_ATTENDANCE)), "1");
    with_grid(&page, window, cx, |grid, window, cx| {
        grid.cancel_edit(window, cx)
    });
    with_grid(&page, window, cx, |grid, window, cx| {
        grid.begin_edit(LAST_ROW, COL_ATTENDANCE, window, cx)
    });
    press(window, cx, "enter");
    look(window, cx, |window, cx| {
        assert_eq!(
            page.read(cx).grid.read(cx).editing_cell(cx),
            None,
            "最后一行按回车应结束编辑"
        );
        assert!(page.read(cx).grid.read(cx).table_is_focused(window, cx));
    });

    // 最后一行最后一格之后按 Tab：结束编辑
    with_grid(&page, window, cx, |grid, window, cx| {
        grid.begin_edit(LAST_ROW, LAST_COL, window, cx)
    });
    press(window, cx, "tab");
    look(window, cx, |window, cx| {
        assert_eq!(
            page.read(cx).grid.read(cx).editing_cell(cx),
            None,
            "最后一格之后应结束编辑"
        );
        assert!(
            window
                .try_find(cell_input_id(PREFIX, LAST_ROW, LAST_COL))
                .is_none()
        );
        assert!(page.read(cx).grid.read(cx).table_is_focused(window, cx));
    });

    // 方向键（组件库自带的行为，确认一遍）：表格拿到焦点后在可编辑的格之间移动、跳过只读列；上下换行
    focus_table(&page, window, cx);
    with_grid(&page, window, cx, |grid, _, cx| {
        grid.select_cell(0, COL_VILLAGE, cx)
    });
    press(window, cx, "right");
    look(window, cx, |_, cx| {
        assert_eq!(
            page.read(cx).grid.read(cx).selected_cell(cx),
            Some((0, COL_PENSION)),
            "右方向键应跳过只读的应发工资"
        );
    });
    press(window, cx, "left");
    look(window, cx, |_, cx| {
        assert_eq!(
            page.read(cx).grid.read(cx).selected_cell(cx),
            Some((0, COL_VILLAGE))
        )
    });
    press(window, cx, "down");
    look(window, cx, |_, cx| {
        assert_eq!(
            page.read(cx).grid.read(cx).selected_cell(cx),
            Some((1, COL_VILLAGE))
        )
    });
    // 跳格时每一批改动各报一次：到这里一共 2 批
    assert_eq!(commits(&events(&page, window, cx)), 2);
}

/// 不能编辑的行（本月不计发的人）Tab 和回车都跳过去。
#[gpui_kit::test]
fn tab_and_enter_skip_rows_that_cannot_be_edited(cx: &mut TestAppContext) {
    let (window, page) = open(cx);
    configure(&page, window, cx, |page, _, cx| {
        page.dimmed[1] = true;
        page.push_rows(cx);
    });
    with_grid(&page, window, cx, |grid, window, cx| {
        grid.begin_edit(0, COL_REMARK, window, cx)
    });
    press(window, cx, "tab");
    assert_eq!(
        editing(&page, window, cx),
        Some((2, COL_ATTENDANCE)),
        "Tab 应跳过第 1 行"
    );
    with_grid(&page, window, cx, |grid, window, cx| {
        grid.cancel_edit(window, cx)
    });
    with_grid(&page, window, cx, |grid, window, cx| {
        grid.begin_edit(0, COL_ATTENDANCE, window, cx)
    });
    press(window, cx, "enter");
    assert_eq!(
        editing(&page, window, cx),
        Some((2, COL_ATTENDANCE)),
        "回车也应跳过第 1 行"
    );
}

// ---------------------------------------------------------------------------
// 验收：整块粘贴的落点
// ---------------------------------------------------------------------------

/// 粘贴一块 3 × 4 的文本：只写可编辑的格，只读列上的、越出右边界和底边的都丢弃；回调（`Paste` 事件）给出的
/// 行、列、原文正确。组件自己一格都不写，页面确认之后才写进去。
#[gpui_kit::test]
fn pasting_a_block_only_writes_editable_cells_and_drops_the_rest(cx: &mut TestAppContext) {
    let (window, page) = open(cx);
    // 3 行 × 4 列，从倒数第二行的公积金起铺：每行第 2 格落在只读的实发工资上、第 4 格越出右边界，
    // 第 3 行越出底边
    const BLOCK: &str = "11.11\t22.22\t备注甲\t44.44\n55.66\t66.66\t备注乙\t88.88\n9\t8\t7\t6\n";
    const ANCHOR: (usize, usize) = (LAST_ROW - 1, COL_HOUSING_FUND);
    copy(cx, BLOCK);
    focus_table(&page, window, cx);
    with_grid(&page, window, cx, |grid, _, cx| {
        grid.select_cell(ANCHOR.0, ANCHOR.1, cx)
    });
    let before: Vec<Vec<String>> = look(window, cx, |_, cx| page.read(cx).stored.clone());
    press(window, cx, "ctrl-v");

    let recorded = events(&page, window, cx);
    let pastes: Vec<&GridEvent> = recorded
        .iter()
        .filter(|event| matches!(event, GridEvent::Paste { .. }))
        .collect();
    assert_eq!(pastes.len(), 1, "按一次 Ctrl+V 只报一次 Paste");
    let GridEvent::Paste { text, anchor, plan } = pastes[0] else {
        unreachable!()
    };
    assert_eq!(text, BLOCK, "原文原样交给页面");
    assert_eq!(*anchor, ANCHOR);
    assert_eq!(plan.anchor, ANCHOR);
    assert_eq!(plan.width, 4);
    let landed: Vec<(usize, usize, &str)> = plan
        .cells
        .iter()
        .map(|cell| (cell.row, cell.col, cell.text.as_str()))
        .collect();
    assert_eq!(
        landed,
        vec![
            (LAST_ROW - 1, COL_HOUSING_FUND, "11.11"),
            (LAST_ROW - 1, COL_REMARK, "备注甲"),
            (LAST_ROW, COL_HOUSING_FUND, "55.66"),
            (LAST_ROW, COL_REMARK, "备注乙"),
        ],
        "只写可编辑的格：实发工资上的两格、越出右边界的两格、越出底边的一行都不写"
    );
    // 丢弃：两行各 2 格（只读、越界），加上越出底边的一整行 4 格
    assert_eq!(plan.skipped, 8);
    // 组件自己什么都不写
    assert_eq!(
        look(window, cx, |_, cx| page.read(cx).stored.clone()),
        before,
        "预览确认之前什么都不能写"
    );

    // 页面在预览里确认：才写进去
    act(&page, window, cx, |page, window, cx| {
        page.confirm_paste(window, cx)
    });
    let after = look(window, cx, |_, cx| page.read(cx).stored.clone());
    let mut expected = before.clone();
    expected[LAST_ROW - 1][COL_HOUSING_FUND] = "11.11".to_string();
    expected[LAST_ROW - 1][COL_REMARK] = "备注甲".to_string();
    expected[LAST_ROW][COL_HOUSING_FUND] = "55.66".to_string();
    expected[LAST_ROW][COL_REMARK] = "备注乙".to_string();
    assert_eq!(after, expected);
    look(window, cx, |window, cx| {
        assert!(
            page.read(cx).grid.read(cx).table_is_focused(window, cx),
            "关掉预览后光标回到表格"
        );
    });
}

/// 起点落在只读格上时落到右边第一个可编辑的格；越出右边界、底边的部分丢弃（落点计算本身）。
#[gpui_kit::test]
fn paste_onto_a_read_only_cell_starts_at_the_next_editable_one(cx: &mut TestAppContext) {
    let (window, page) = open(cx);
    copy(cx, "1\t2\n");
    focus_table(&page, window, cx);
    // 起点在只读的应发工资上
    with_grid(&page, window, cx, |grid, _, cx| {
        grid.select_cell(0, COL_GROSS_PAY, cx)
    });
    press(window, cx, "ctrl-v");
    let recorded = events(&page, window, cx);
    let Some(GridEvent::Paste { anchor, plan, .. }) = recorded.last() else {
        panic!("应有 Paste 事件：{recorded:?}");
    };
    assert_eq!(*anchor, (0, COL_GROSS_PAY), "事件里的起点是选中的格");
    assert_eq!(
        plan.anchor,
        (0, COL_PENSION),
        "落点从右边第一个可编辑的格起"
    );
    assert_eq!(plan.cells.len(), 2);
    assert_eq!(plan.skipped, 0);

    // 起点在固定列的姓名上：同样落到第一个可编辑的格
    cx.update(|cx| page.update(cx, |page, _| page.events.clear()));
    with_grid(&page, window, cx, |grid, _, cx| {
        grid.select_cell(0, COL_NAME, cx)
    });
    press(window, cx, "ctrl-v");
    let recorded = events(&page, window, cx);
    let Some(GridEvent::Paste { plan, .. }) = recorded.last() else {
        panic!("应有 Paste 事件：{recorded:?}");
    };
    assert_eq!(plan.anchor, (0, COL_ATTENDANCE));

    // 右边已经没有可编辑的列：整块丢弃，但仍然报给页面
    cx.update(|cx| page.update(cx, |page, _| page.events.clear()));
    with_grid(&page, window, cx, |grid, _, cx| {
        grid.select_cell(0, LAST_COL, cx)
    });
    copy(cx, "1\t2\n");
    press(window, cx, "ctrl-v");
    let recorded = events(&page, window, cx);
    let Some(GridEvent::Paste { plan, .. }) = recorded.last() else {
        panic!("应有 Paste 事件：{recorded:?}");
    };
    assert_eq!(plan.anchor, (0, LAST_COL));
    assert_eq!(plan.cells.len(), 1, "只有起点那一格写得进");
    assert_eq!(plan.skipped, 1, "越出右边界的一格丢弃");
}

/// 剪贴板里没有可粘贴的文本时按 Ctrl+V：只发一句提示，不发 `Paste`。
#[gpui_kit::test]
fn ctrl_v_without_text_in_the_clipboard_only_notices(cx: &mut TestAppContext) {
    let (window, page) = open(cx);
    copy(cx, "\n\n");
    focus_table(&page, window, cx);
    press(window, cx, "ctrl-v");
    let recorded = events(&page, window, cx);
    assert_eq!(recorded.len(), 1, "只发一条提示：{recorded:?}");
    assert_eq!(
        recorded[0],
        GridEvent::Notice("剪贴板里没有可粘贴的内容".to_string())
    );
}

// ---------------------------------------------------------------------------
// 验收：每批改动回调给出的内容
// ---------------------------------------------------------------------------

/// 每确认一批改动只报一次：行、列、原文都对；原文没变的确认不算一批；被页面拦下的那批不重复报；
/// 整块粘贴只报一次 `Paste`、由页面确认后写入，不另报 `Commit`。
#[gpui_kit::test]
fn each_committed_batch_is_reported_once(cx: &mut TestAppContext) {
    let (window, page) = open(cx);
    let change = |row: usize, col: usize, text: &str| GridChange {
        row,
        col,
        text: text.to_string(),
    };
    let commits_of = |events: &[GridEvent]| -> Vec<Vec<GridChange>> {
        events
            .iter()
            .filter_map(|event| match event {
                GridEvent::Commit(changes) => Some(changes.clone()),
                _ => None,
            })
            .collect()
    };

    // 打字本身不发 Commit；回车才发，一次一批
    edit(&page, window, cx, (0, COL_ATTENDANCE), "1500.50");
    assert!(
        commits_of(&events(&page, window, cx)).is_empty(),
        "打字不发 Commit"
    );
    press(window, cx, "enter");
    assert_eq!(
        commits_of(&events(&page, window, cx)),
        vec![vec![change(0, COL_ATTENDANCE, "1500.50")]],
        "回车一次只报一批，行、列、原文都对"
    );
    assert_eq!(
        value(&page, window, cx, (0, COL_ATTENDANCE)),
        "1500.50",
        "页面按回调写进去了"
    );
    assert_eq!(
        editing(&page, window, cx),
        Some((1, COL_ATTENDANCE)),
        "页面收下之后跳到下一行同一列"
    );

    // 原文没动就确认：不是一批改动
    press(window, cx, "enter");
    assert_eq!(commits_of(&events(&page, window, cx)).len(), 1);
    assert_eq!(editing(&page, window, cx), Some((2, COL_ATTENDANCE)));

    // Tab 确认：又一批
    with_grid(&page, window, cx, |grid, window, cx| {
        grid.set_editing_value("7", window, cx)
    });
    press(window, cx, "tab");
    assert_eq!(
        commits_of(&events(&page, window, cx)).pop(),
        Some(vec![change(2, COL_ATTENDANCE, "7")]),
        "Tab 确认的那一批"
    );
    assert_eq!(editing(&page, window, cx), Some((2, COL_VILLAGE)));
    with_grid(&page, window, cx, |grid, window, cx| {
        grid.cancel_edit(window, cx)
    });

    // 被页面拦下的一批：留在编辑、描红；点别处不把同一段文字再报一遍
    let rejected_before = value(&page, window, cx, (5, COL_REMARK));
    configure(&page, window, cx, |page, _, _| {
        page.reject_with = Some("不是金额，请写成 1234.56".to_string())
    });
    edit(&page, window, cx, (5, COL_REMARK), "测试备注");
    press(window, cx, "enter");
    let rejected_commits = commits_of(&events(&page, window, cx)).len();
    assert_eq!(rejected_commits, 3, "被拦下的那一批也只报一次");
    assert_eq!(
        editing(&page, window, cx),
        Some((5, COL_REMARK)),
        "被拦下留在编辑"
    );
    look(window, cx, |window, cx| {
        assert!(
            window
                .find(cell_input_id(PREFIX, 5, COL_REMARK))
                .focused()
                .is_some()
        );
        assert_eq!(
            page.read(cx).grid.read(cx).problem().as_deref(),
            Some("不是金额，请写成 1234.56")
        );
    });
    look(window, cx, |window, cx| {
        window.click(cell_id(6, COL_NO), cx)
    });
    assert_eq!(
        commits_of(&events(&page, window, cx)).len(),
        rejected_commits,
        "点别处不重报被拦下的文字"
    );
    assert_eq!(editing(&page, window, cx), Some((5, COL_REMARK)));
    // 被拦下的那一格没有写进去
    assert_eq!(value(&page, window, cx, (5, COL_REMARK)), rejected_before);
    // 点别处之后编辑框让出了光标（焦点到了表格上），但这一格仍在编辑、仍记着原因；点回编辑框接着改
    look(window, cx, |window, cx| {
        assert_eq!(
            window.find(cell_input_id(PREFIX, 5, COL_REMARK)).focused(),
            Some(false)
        );
        assert!(page.read(cx).grid.read(cx).table_is_focused(window, cx));
    });
    look(window, cx, |window, cx| {
        window.click(cell_input_id(PREFIX, 5, COL_REMARK), cx)
    });
    // 改了文字、页面不再拦：新的一批，只报一次
    with_grid(&page, window, cx, |grid, window, cx| {
        grid.set_editing_value("改好了", window, cx)
    });
    configure(&page, window, cx, |page, _, _| page.reject_with = None);
    press(window, cx, "enter");
    assert_eq!(
        commits_of(&events(&page, window, cx)).pop(),
        Some(vec![change(5, COL_REMARK, "改好了")])
    );
    assert_eq!(value(&page, window, cx, (5, COL_REMARK)), "改好了");

    // 整块粘贴：只报一次 Paste，组件自己不写、也不另报 Commit；页面确认后写入
    let single_commits = commits_of(&events(&page, window, cx)).len();
    copy(cx, "11.11\t22.22\n33.33\t44.44\n");
    focus_table(&page, window, cx);
    with_grid(&page, window, cx, |grid, _, cx| {
        grid.select_cell(1, COL_ATTENDANCE, cx)
    });
    let before: Vec<String> = [
        (1, COL_ATTENDANCE),
        (1, COL_VILLAGE),
        (2, COL_ATTENDANCE),
        (2, COL_VILLAGE),
    ]
    .iter()
    .map(|&cell| value(&page, window, cx, cell))
    .collect();
    assert_ne!(before, ["11.11", "22.22", "33.33", "44.44"]);
    press(window, cx, "ctrl-v");
    let recorded = events(&page, window, cx);
    assert_eq!(
        recorded
            .iter()
            .filter(|event| matches!(event, GridEvent::Paste { .. }))
            .count(),
        1,
        "按一次 Ctrl+V 只报一次 Paste"
    );
    let values: Vec<String> = [
        (1, COL_ATTENDANCE),
        (1, COL_VILLAGE),
        (2, COL_ATTENDANCE),
        (2, COL_VILLAGE),
    ]
    .iter()
    .map(|&cell| value(&page, window, cx, cell))
    .collect();
    assert_eq!(values, before, "组件自己不写");
    act(&page, window, cx, |page, window, cx| {
        page.confirm_paste(window, cx)
    });
    let values: Vec<String> = [
        (1, COL_ATTENDANCE),
        (1, COL_VILLAGE),
        (2, COL_ATTENDANCE),
        (2, COL_VILLAGE),
    ]
    .iter()
    .map(|&cell| value(&page, window, cx, cell))
    .collect();
    assert_eq!(values, ["11.11", "22.22", "33.33", "44.44"]);
    assert_eq!(
        commits_of(&events(&page, window, cx)).len(),
        single_commits,
        "粘贴的那一批不另报 Commit"
    );
}

// ---------------------------------------------------------------------------
// 验收：无障碍编号
// ---------------------------------------------------------------------------

/// 模拟读屏软件接入后画几帧：启动帧、选中一格、正在编辑、滚到最右再编辑、带着合计行。
/// 有重复的编号时引擎在调试版里直接 panic（`AGENTS.md` 第 10 节）。
#[gpui_kit::test]
fn accessibility_ids_stay_unique_when_a_cell_is_editing(cx: &mut TestAppContext) {
    let (window, page) = open(cx);
    let mut visual = VisualTestContext::from_window(window, cx);
    // 先模拟读屏接入再画启动帧：使用者就是在这一帧崩的
    visual.simulate_accessibility_activation();
    look(window, cx, |_, cx| {
        assert_eq!(page.read(cx).grid.read(cx).editing_cell(cx), None)
    });

    // 选中一格、正在编辑
    with_grid(&page, window, cx, |grid, _, cx| {
        grid.select_cell(3, COL_VILLAGE, cx)
    });
    look(window, cx, |window, _| {
        assert!(window.find(cell_id(3, COL_VILLAGE)).visible())
    });
    edit(&page, window, cx, (3, COL_ATTENDANCE), "12");
    look(window, cx, |window, _| {
        assert!(
            window
                .find(cell_input_id(PREFIX, 3, COL_ATTENDANCE))
                .focused()
                .is_some()
        );
    });
    with_grid(&page, window, cx, |grid, window, cx| {
        grid.cancel_edit(window, cx)
    });

    // 滚到最右边，在最右边的格里编辑
    with_grid(&page, window, cx, |grid, _, cx| {
        grid.scroll_to_far_right(cx)
    });
    look(window, cx, |window, _| {
        assert!(window.find(header_id(LAST_COL)).visible())
    });
    edit(&page, window, cx, (5, LAST_COL), "备注");
    look(window, cx, |window, _| {
        assert!(window.find(cell_input_id(PREFIX, 5, LAST_COL)).visible());
    });
    with_grid(&page, window, cx, |grid, window, cx| {
        grid.cancel_edit(window, cx)
    });

    // 带着合计行、页面自己画的格
    configure(&page, window, cx, |page, _, cx| {
        page.show_totals(cx);
        page.enable_name_painter(cx);
    });
    edit(&page, window, cx, (7, COL_ATTENDANCE), "5");
    look(window, cx, |window, _| {
        assert!(
            window
                .find(cell_input_id(PREFIX, 7, COL_ATTENDANCE))
                .visible()
        );
        assert!(window.find(total_id(COL_NO)).visible());
        assert!(
            window
                .find(ElementId::from(("painted-name", 7usize)))
                .visible()
        );
    });
    with_grid(&page, window, cx, |grid, window, cx| {
        grid.cancel_edit(window, cx)
    });
}

// ---------------------------------------------------------------------------
// 验收：和一期的 table_fit::host 共存
// ---------------------------------------------------------------------------

/// 可编辑表格放进一期的 `table_fit::host` 里有真正的高度、第 0 行画出来了：窗口 1366 × 768、最大化、
/// 最小窗口三种大小都是这样。小验证的工程依赖不到 `hr-ui`，这一条只在这里查得出来
/// （`docs/phase2-dev/grid-spike.md` 第四节、总纲 WP22 的验收）。
#[gpui_kit::test]
fn the_grid_gets_real_height_inside_table_fit_host(cx: &mut TestAppContext) {
    let (window, page) = open(cx);
    let mut heights: Vec<f32> = Vec::new();
    for (width, height) in [(1366., 768.), (2560., 1400.), (1024., 640.)] {
        cx.simulate_window_resize(window, size(px(width), px(height)));
        look(window, cx, |window, cx| {
            // 组件的根节点就是一期的 table_fit::host：带表格实体编号的容器（"table-fit-编号"），
            // 表格直接放在它里面
            let table = window.within("page-card").find("table");
            let path = format!("{:?}", table.path());
            assert!(
                path.contains("table-fit-"),
                "表格的上级应是 table_fit::host：{path}"
            );
            let (table, card) = (table.bounds(), window.find("page-card").bounds());
            assert!(
                table.top() >= card.top() && table.bottom() <= card.bottom() + px(1.),
                "表格应在卡片里：{table:?} {card:?}"
            );
            let row = window
                .within("page-card")
                .find(ElementId::from(("row", 0usize)))
                .bounds();
            let drawn = f32::from(table.size.height);
            assert!(
                drawn >= MIN_TABLE_HEIGHT,
                "{width} × {height} 的窗口里表格只有 {drawn}px 高，数据行没有地方画"
            );
            assert!(
                row.top() >= table.top()
                    && row.bottom() <= table.bottom()
                    && row.size.height > px(0.),
                "第 0 行应画在表格里：{row:?} {table:?}"
            );
            // 表格吃掉卡片里剩下的高度：底下只剩状态行
            let status = window.find("page-status").bounds();
            assert!(
                table.bottom() <= status.top() + px(1.) && table.bottom() >= px(height - 120.),
                "表格应一直排到状态行上面：{table:?} {status:?}"
            );
            // 各列保持基准宽度（这张表比任何窗口都宽……2560 宽时铺满，另算）
            if width < 1700. {
                assert_eq!(
                    page.read(cx).grid.read(cx).column_width(0, cx),
                    Some(px(columns()[0].base))
                );
            }
            heights.push(drawn);
        });
    }
    assert!(heights[1] > heights[0], "窗口变大表格应变高：{heights:?}");
    assert!(heights[2] < heights[0], "窗口变小表格应变矮：{heights:?}");

    // 窗口比各列基准宽度之和宽时（2560）：多出来的宽度按比例分给各列，各列加起来等于表格宽度
    cx.simulate_window_resize(window, size(px(2560.), px(1400.)));
    look(window, cx, |window, cx| {
        let table = window.find("table").bounds();
        let total: f32 = (0..=LAST_COL)
            .map(|col| {
                f32::from(
                    page.read(cx)
                        .grid
                        .read(cx)
                        .column_width(col, cx)
                        .unwrap_or(px(0.)),
                )
            })
            .sum();
        let base: f32 = columns().iter().map(|column| column.base).sum();
        assert!(
            total > base,
            "宽窗口里各列应变宽：合计 {total}，基准 {base}"
        );
        assert!(
            (total - f32::from(table.size.width)).abs() < 4.,
            "各列应铺满表格宽度：{total} 对 {:?}",
            table.size.width
        );
    });
}

// ---------------------------------------------------------------------------
// 小验证踩过的坑，逐条钉住（`docs/phase2-dev/grid-spike.md` 第三节、第五节、第九节）
// ---------------------------------------------------------------------------

/// 比得了的列里，合计格和上面的表头左边缘、宽度都对得上；返回比了几列。
fn assert_totals_line_up(window: &mut Window, when: &str) -> usize {
    let mut compared = 0;
    for col in 0..=LAST_COL {
        let (Some(header), Some(total)) = (
            window.try_find(header_id(col)),
            window.try_find(total_id(col)),
        ) else {
            continue;
        };
        if !header.visible() {
            continue;
        }
        let (header, total) = (header.bounds(), total.bounds());
        assert!(
            (header.left() - total.left()).abs() <= px(1.),
            "{when}：第 {col} 列对不上，表头 {header:?}，合计 {total:?}"
        );
        assert!(
            (header.size.width - total.size.width).abs() <= px(1.),
            "{when}：第 {col} 列宽度不一样，表头 {header:?}，合计 {total:?}"
        );
        compared += 1;
    }
    assert!(compared >= 8, "{when}：只比了 {compared} 列，太少了");
    compared
}

/// 双击可编辑的格：这一格变成输入框，光标在框里，内容是原文；选中格变了会报 `Move`。
#[gpui_kit::test]
fn double_click_opens_an_editor_with_the_original_value(cx: &mut TestAppContext) {
    let (window, page) = open(cx);
    let before = value(&page, window, cx, (0, COL_ATTENDANCE));
    look(window, cx, |window, cx| {
        assert!(
            window
                .try_find(cell_input_id(PREFIX, 0, COL_ATTENDANCE))
                .is_none()
        );
        window.double_click(cell_id(0, COL_ATTENDANCE), cx);
    });
    look(window, cx, |window, cx| {
        let editor = window.find(cell_input_id(PREFIX, 0, COL_ATTENDANCE));
        assert_eq!(editor.focused(), Some(true), "进入编辑后光标应在输入框里");
        assert_eq!(
            page.read(cx).grid.read(cx).editing_cell(cx),
            Some((0, COL_ATTENDANCE))
        );
        assert_eq!(
            page.read(cx).grid.read(cx).editing_value(cx),
            before,
            "输入框里应是原文"
        );
        assert_eq!(
            page.read(cx).grid.read(cx).selected_cell(cx),
            Some((0, COL_ATTENDANCE))
        );
        // 编辑框落在格子里面
        let cell = window.find(cell_id(0, COL_ATTENDANCE)).bounds();
        let editor = editor.bounds();
        assert!(
            editor.left() >= cell.left()
                && editor.right() <= cell.right() + px(1.)
                && editor.top() >= cell.top()
                && editor.bottom() <= cell.bottom() + px(1.),
            "编辑框应落在格子里：编辑框 {editor:?}，格子 {cell:?}"
        );
    });
    assert_eq!(
        events(&page, window, cx),
        vec![GridEvent::Move(Some((0, COL_ATTENDANCE)))]
    );
}

/// 打字后按 Esc：值不变，编辑结束，这一格仍是选中的格，光标回到表格。
/// 分册写的"在表格的按键上下文里绑 Esc"行不通（组件库的表格自己把 Esc 绑成清选择，它比页面深），
/// 做法是在编辑框外面套一层按键上下文（小验证第三节 3.1）。
#[gpui_kit::test]
fn escape_discards_the_edit_and_keeps_the_cell_selected(cx: &mut TestAppContext) {
    let (window, page) = open(cx);
    let before = value(&page, window, cx, (0, COL_ATTENDANCE));
    edit(&page, window, cx, (0, COL_ATTENDANCE), "999.99");
    assert_eq!(
        editing(&page, window, cx),
        Some((0, COL_ATTENDANCE)),
        "按 Esc 之前应在编辑"
    );
    press(window, cx, "escape");
    look(window, cx, |window, cx| {
        let grid = page.read(cx).grid.read(cx);
        assert_eq!(grid.editing_cell(cx), None, "Esc 应结束编辑");
        assert_eq!(
            grid.edit_text(0, COL_ATTENDANCE, cx).as_deref(),
            Some(before.as_str()),
            "Esc 应保持原值"
        );
        assert_eq!(
            grid.selected_cell(cx),
            Some((0, COL_ATTENDANCE)),
            "Esc 应保持选中：组件库自己的 Esc 清选择没轮到"
        );
        assert!(grid.table_is_focused(window, cx), "Esc 之后光标应回到表格");
        assert!(
            window
                .try_find(cell_input_id(PREFIX, 0, COL_ATTENDANCE))
                .is_none()
        );
    });
    assert_eq!(value(&page, window, cx, (0, COL_ATTENDANCE)), before);
    assert_eq!(
        commits(&events(&page, window, cx)),
        0,
        "取消的修改不交给页面"
    );
}

/// 点到别处也保存（第 0 期的做法）。
/// 这里故意点只读格：组件库对不可选中的列点了不选中，保存靠的是编辑框宿主层上"外面按下"的监听
/// （小验证第三节 3.2）。点编辑框自己不触发，真人才好在框里挪光标。
#[gpui_kit::test]
fn leaving_the_editor_saves_a_valid_value(cx: &mut TestAppContext) {
    let (window, page) = open(cx);
    edit(&page, window, cx, (0, COL_ATTENDANCE), "1500.50");
    look(window, cx, |window, cx| {
        window.click(cell_input_id(PREFIX, 0, COL_ATTENDANCE), cx)
    });
    look(window, cx, |_, cx| {
        assert_eq!(
            page.read(cx).grid.read(cx).editing_cell(cx),
            Some((0, COL_ATTENDANCE)),
            "点编辑框里面不应结束编辑"
        );
        assert_eq!(commit_count(&page, cx), 0);
    });
    // 点固定列的一个只读格：结束编辑并保存
    look(window, cx, |window, cx| {
        window.click(cell_id(1, COL_NO), cx)
    });
    look(window, cx, |_, cx| {
        assert_eq!(
            page.read(cx).grid.read(cx).editing_cell(cx),
            None,
            "点到别处应结束编辑"
        );
        assert_eq!(
            page.read(cx).stored[0][COL_ATTENDANCE],
            "1500.50",
            "保存下来的值交给了页面"
        );
        assert_eq!(commit_count(&page, cx), 1, "保存下来的那格只报一批");
    });
}

/// 正在编辑的格被横向滚出视野：输入框不再画出来，值在滚走的那一刻交给了页面；纵向同理，视野里的行不会被误写。
/// 规则来自小验证第三节 3.3：输入框元素不画了，按键就没有去处。
#[gpui_kit::test]
fn an_editor_scrolled_out_of_view_is_committed(cx: &mut TestAppContext) {
    let (window, page) = open(cx);
    let before = value(&page, window, cx, (0, COL_ATTENDANCE));
    assert_ne!(before, "1500.50");
    edit(&page, window, cx, (0, COL_ATTENDANCE), "1500.50");
    with_grid(&page, window, cx, |grid, _, cx| {
        grid.scroll_to_far_right(cx)
    });
    look(window, cx, |window, cx| {
        assert!(
            !page
                .read(cx)
                .grid
                .read(cx)
                .visible_columns(cx)
                .contains(&COL_ATTENDANCE),
            "考勤扣款应已滚出视野"
        );
        assert!(
            window
                .try_find(cell_input_id(PREFIX, 0, COL_ATTENDANCE))
                .is_none(),
            "编辑框不再画出来"
        );
        assert_eq!(
            page.read(cx).grid.read(cx).editing_cell(cx),
            None,
            "滚出视野就结束编辑"
        );
        assert!(
            page.read(cx).grid.read(cx).table_is_focused(window, cx),
            "焦点在表格上，下一次 Ctrl+V 才接得到"
        );
    });
    assert_eq!(
        value(&page, window, cx, (0, COL_ATTENDANCE)),
        "1500.50",
        "值在滚走的那一刻交给了页面"
    );
    assert_eq!(commits(&events(&page, window, cx)), 1);

    // 纵向：编辑第 0 行时滚到最后一行
    let last_before = value(&page, window, cx, (LAST_ROW, COL_REMARK));
    edit(&page, window, cx, (0, COL_REMARK), "纵向滚走");
    with_grid(&page, window, cx, |grid, _, cx| grid.scroll_to_bottom(cx));
    look(window, cx, |window, cx| {
        assert!(
            window.find(cell_id(LAST_ROW, COL_NAME)).visible(),
            "应滚到最后一行"
        );
        assert_eq!(
            page.read(cx).grid.read(cx).editing_cell(cx),
            None,
            "滚出视野就结束编辑"
        );
    });
    assert_eq!(value(&page, window, cx, (0, COL_REMARK)), "纵向滚走");
    assert_eq!(
        value(&page, window, cx, (LAST_ROW, COL_REMARK)),
        last_before,
        "视野里的行没被误写"
    );
    // 已经不在编辑了：再按回车不会打开别的格
    press(window, cx, "enter");
    assert_eq!(editing(&page, window, cx), None);
    assert_eq!(commits(&events(&page, window, cx)), 2);
}

/// 只露出一半的格不算滚出视野：编辑框还画得出来，仍在编辑，回车照常交出这一格。
#[gpui_kit::test]
fn a_half_scrolled_editor_stays_in_edit(cx: &mut TestAppContext) {
    let (window, page) = open(cx);
    edit(&page, window, cx, (0, COL_ATTENDANCE), "66.66");
    // 考勤扣款在滚动区里的起点，加上 60px：滚这么多之后它只剩右边 60px 露在视口的左边
    let scrolled = look(window, cx, |_, cx| {
        (FIXED_COLUMNS..COL_ATTENDANCE)
            .map(|col| {
                f32::from(
                    page.read(cx)
                        .grid
                        .read(cx)
                        .column_width(col, cx)
                        .unwrap_or(px(120.)),
                )
            })
            .sum::<f32>()
            + 60.
    });
    with_grid(&page, window, cx, |grid, _, cx| {
        grid.scroll_horizontally_to(scrolled, cx)
    });
    look(window, cx, |window, cx| {
        let editor = window.try_find(cell_input_id(PREFIX, 0, COL_ATTENDANCE));
        let bounds = editor.as_ref().map(|editor| editor.bounds());
        assert!(
            editor.is_some_and(|editor| editor.visible()),
            "半露的编辑框应还画着：{bounds:?}"
        );
        assert_eq!(
            page.read(cx).grid.read(cx).editing_cell(cx),
            Some((0, COL_ATTENDANCE)),
            "半露不算滚出视野"
        );
        assert_eq!(commit_count(&page, cx), 0);
    });
    press(window, cx, "enter");
    assert_eq!(value(&page, window, cx, (0, COL_ATTENDANCE)), "66.66");
    assert_eq!(editing(&page, window, cx), Some((1, COL_ATTENDANCE)));
}

/// 跳到的列在屏幕外时自动滚进视野，编辑框落在格子里；跳回去也一样。
#[gpui_kit::test]
fn tabbing_into_a_scrolled_away_column_scrolls_it_into_view(cx: &mut TestAppContext) {
    let (window, page) = open(cx);
    // 一开始备注这一列在屏幕外。组件库报的"可见范围"两头各多留了两列（画出来但不在视口里），
    // 所以"在不在屏幕上"按表头元素判
    look(window, cx, |window, _| {
        let remark = window.try_find(header_id(COL_REMARK));
        assert!(
            remark.as_ref().is_none_or(|header| !header.visible()),
            "一开始备注列应在屏幕外：{remark:?}"
        );
    });
    assert_eq!(scroll(&page, window, cx), px(0.));
    // 从驻村补贴一路 Tab：7、8、9、10 都可编辑一格一格停，跳过只读的实发工资（11）到备注（12）
    with_grid(&page, window, cx, |grid, window, cx| {
        grid.begin_edit(0, COL_VILLAGE, window, cx)
    });
    for expected in [
        COL_PENSION,
        COL_UNEMPLOYMENT,
        COL_MEDICAL,
        COL_HOUSING_FUND,
        COL_REMARK,
    ] {
        press(window, cx, "tab");
        assert_eq!(editing(&page, window, cx), Some((0, expected)));
    }
    look(window, cx, |window, cx| {
        assert!(
            page.read(cx)
                .grid
                .read(cx)
                .visible_columns(cx)
                .contains(&COL_REMARK)
        );
        assert!(f32::from(scrolled(&page, cx)) > 0., "应横向滚动过");
        let editor = window.find(cell_input_id(PREFIX, 0, COL_REMARK));
        assert!(
            editor.visible(),
            "编辑框应画在视野里：{:?}",
            editor.bounds()
        );
        let cell = window.find(cell_id(0, COL_REMARK)).bounds();
        let editor = editor.bounds();
        assert!(
            editor.left() >= cell.left()
                && editor.right() <= cell.right() + px(1.)
                && editor.top() >= cell.top()
                && editor.bottom() <= cell.bottom() + px(1.),
            "编辑框应落在格子里：编辑框 {editor:?}，格子 {cell:?}"
        );
    });
    // 跳回去时同样滚进视野：12 → 10 → 9 → 8 → 7
    for _ in 0..4 {
        press(window, cx, "shift-tab");
    }
    look(window, cx, |window, cx| {
        assert_eq!(
            page.read(cx).grid.read(cx).editing_cell(cx),
            Some((0, COL_PENSION))
        );
        assert!(
            window.find(cell_input_id(PREFIX, 0, COL_PENSION)).visible(),
            "跳回去的编辑框也应画在视野里"
        );
    });
}

/// 没在编辑时按 Tab：不被表格接住，交给根节点做焦点遍历（键盘用户才走得出去，小验证第九节）。
#[gpui_kit::test]
fn tab_while_not_editing_is_left_to_the_root_focus_traversal(cx: &mut TestAppContext) {
    let (window, page) = open(cx);
    focus_table(&page, window, cx);
    press(window, cx, "tab");
    look(window, cx, |window, cx| {
        assert_eq!(
            page.read(cx).grid.read(cx).editing_cell(cx),
            None,
            "没在编辑时 Tab 不应进入编辑"
        );
        assert!(
            !page.read(cx).grid.read(cx).table_is_focused(window, cx),
            "焦点应离开表格，走到下一个控件"
        );
        assert_eq!(
            window.find("page-button").focused(),
            Some(true),
            "焦点走到页面上表格后面的控件上"
        );
    });
}

/// 编辑中按 Ctrl+Z / Ctrl+Y：是输入框自己的撤销重做，不动页面；不在编辑时才把 Undo / Redo 交给页面。
#[gpui_kit::test]
fn ctrl_z_and_ctrl_y_belong_to_the_input_while_editing(cx: &mut TestAppContext) {
    let (window, page) = open(cx);
    let before = value(&page, window, cx, (0, COL_ATTENDANCE));
    with_grid(&page, window, cx, |grid, window, cx| {
        grid.begin_edit(0, COL_ATTENDANCE, window, cx)
    });
    // 真人打字走输入框自己的路径，这样它才有自己的撤销记录
    look(window, cx, |window, cx| window.input("159", cx));
    let typed = format!("{before}159");
    assert_eq!(
        look(window, cx, |_, cx| page
            .read(cx)
            .grid
            .read(cx)
            .editing_value(cx)),
        typed,
        "打字之后输入框里是原值加上新打的字"
    );
    // 多按几次 Ctrl+Z，直到输入框回到原值
    for _ in 0..6 {
        press(window, cx, "ctrl-z");
        if look(window, cx, |_, cx| {
            page.read(cx).grid.read(cx).editing_value(cx)
        }) == before
        {
            break;
        }
    }
    look(window, cx, |_, cx| {
        assert_eq!(
            page.read(cx).grid.read(cx).editing_value(cx),
            before,
            "Ctrl+Z 应逐步撤销刚打的字"
        );
        assert_eq!(
            page.read(cx).grid.read(cx).editing_cell(cx),
            Some((0, COL_ATTENDANCE)),
            "仍在编辑"
        );
    });
    press(window, cx, "ctrl-y");
    assert_eq!(
        look(window, cx, |_, cx| page
            .read(cx)
            .grid
            .read(cx)
            .editing_value(cx)),
        typed,
        "Ctrl+Y 是输入框的重做"
    );
    assert!(
        !events(&page, window, cx)
            .iter()
            .any(|event| matches!(event, GridEvent::Undo | GridEvent::Redo)),
        "编辑中不把撤销重做交给页面"
    );

    // 不在编辑：交给页面
    with_grid(&page, window, cx, |grid, window, cx| {
        grid.cancel_edit(window, cx)
    });
    cx.update(|cx| page.update(cx, |page, _| page.events.clear()));
    press(window, cx, "ctrl-z");
    assert_eq!(events(&page, window, cx), vec![GridEvent::Undo]);
    press(window, cx, "ctrl-y");
    assert_eq!(
        events(&page, window, cx),
        vec![GridEvent::Undo, GridEvent::Redo]
    );
}

/// 组件交出一批改动后停在编辑状态等页面回话：等回话期间同一段文字不重复交（再按回车、页面再要求提交都一样）；
/// 页面说"收下了"才按使用者确认时的方式跳格——回车交出去的往下走，页面要求提交的留在原地、不碰焦点。
#[gpui_kit::test]
fn a_cell_waits_for_the_page_to_answer_before_moving_on(cx: &mut TestAppContext) {
    let (window, page) = open(cx);
    configure(&page, window, cx, |page, _, _| page.hold_commits = true);

    // 页面要求提交（切月份之前）：交出一批，停在编辑
    edit(&page, window, cx, (3, COL_VILLAGE), "88");
    with_grid(&page, window, cx, |grid, window, cx| {
        grid.request_commit(window, cx)
    });
    assert_eq!(
        commits(&events(&page, window, cx)),
        1,
        "页面要求提交：交出一批"
    );
    assert_eq!(
        look(window, cx, |_, cx| page.read(cx).grid.read(cx).pending()),
        Some(GridChange {
            row: 3,
            col: COL_VILLAGE,
            text: "88".to_string()
        })
    );
    assert_eq!(
        editing(&page, window, cx),
        Some((3, COL_VILLAGE)),
        "等回话期间停在编辑"
    );
    press(window, cx, "enter");
    with_grid(&page, window, cx, |grid, window, cx| {
        grid.request_commit(window, cx)
    });
    assert_eq!(
        commits(&events(&page, window, cx)),
        1,
        "等回话期间同一段文字不重复交"
    );
    // 页面回话"收下了"：留在原地的那一步不抢别处的焦点，编辑结束。光标原本在编辑框里，编辑框收掉之后
    // 它就没有去处了，所以交回表格（方向键、Ctrl+V 才接得到）
    configure(&page, window, cx, |page, window, cx| {
        page.hold_commits = false;
        page.write(&[GridChange {
            row: 3,
            col: COL_VILLAGE,
            text: "88".to_string(),
        }]);
        page.push_rows(cx);
        page.grid
            .update(cx, |grid, cx| grid.commit_accepted(window, cx));
    });
    look(window, cx, |window, cx| {
        assert_eq!(page.read(cx).grid.read(cx).editing_cell(cx), None);
        assert!(
            page.read(cx).grid.read(cx).table_is_focused(window, cx),
            "留在原地的提交：光标还留在收掉的编辑框上，交回表格"
        );
    });

    // 回车交出去的：收下之后才往下走
    configure(&page, window, cx, |page, _, _| page.hold_commits = true);
    edit(&page, window, cx, (5, COL_ATTENDANCE), "77");
    press(window, cx, "enter");
    assert_eq!(commits(&events(&page, window, cx)), 2);
    assert_eq!(
        editing(&page, window, cx),
        Some((5, COL_ATTENDANCE)),
        "页面回话之前不跳格"
    );
    configure(&page, window, cx, |page, window, cx| {
        page.hold_commits = false;
        page.write(&[GridChange {
            row: 5,
            col: COL_ATTENDANCE,
            text: "77".to_string(),
        }]);
        page.push_rows(cx);
        page.grid
            .update(cx, |grid, cx| grid.commit_accepted(window, cx));
    });
    assert_eq!(
        editing(&page, window, cx),
        Some((6, COL_ATTENDANCE)),
        "收下之后到下一行同一列"
    );
}

/// 正在编辑的那一格切月份（界面分册 2.1.4、6.4"没保存就切走"）：页面没先要求提交就换了行集，组件把编辑框
/// 收掉、不提交——上一个月打的字不能挂在新月份同一位置的格上，更不能按新月份的（行、列）交上去。
/// 光标交回表格，方向键和 Ctrl+V 才有去处。
#[gpui_kit::test]
fn replacing_the_rows_closes_the_editor_and_drops_what_was_typed(cx: &mut TestAppContext) {
    let (window, page) = open(cx);
    edit(&page, window, cx, (3, COL_VILLAGE), "88");
    assert_eq!(editing(&page, window, cx), Some((3, COL_VILLAGE)));
    let before = value(&page, window, cx, (3, COL_VILLAGE));
    assert_ne!(before, "88", "前提：打的字还没写进去");

    // 页面换到下一个月（没先要求提交）
    configure(&page, window, cx, |page, _, cx| {
        page.stored = next_month_stored();
        page.push_rows(cx);
    });
    look(window, cx, |window, cx| {
        let grid = page.read(cx).grid.read(cx);
        assert_eq!(grid.editing_cell(cx), None, "换行集之后不再有编辑框");
        assert!(
            window
                .try_find(cell_input_id(PREFIX, 3, COL_VILLAGE))
                .is_none(),
            "那一格的编辑框不画了"
        );
        assert_eq!(
            grid.cell_display(3, COL_VILLAGE, cx).as_deref(),
            Some("2.22"),
            "显示的是新月份的数"
        );
        assert_eq!(grid.pending(), None, "没有交出去等回话的那一格");
        assert_eq!(grid.problem(), None);
        assert!(
            grid.table_is_focused(window, cx),
            "光标原本在编辑框里：交回表格"
        );
    });
    assert_eq!(commits(&events(&page, window, cx)), 0, "换行集不提交");
    assert_eq!(
        value(&page, window, cx, (3, COL_VILLAGE)),
        "2.22",
        "上一个月打的字没有写到新月份的头上"
    );

    // 之后再按回车、Tab：没有编辑框，什么也不会交
    press(window, cx, "enter");
    press(window, cx, "tab");
    assert_eq!(commits(&events(&page, window, cx)), 0);

    // 再进这一格：输入框里是新月份的数，不是上一个月打的字
    with_grid(&page, window, cx, |grid, window, cx| {
        assert!(grid.begin_edit(3, COL_VILLAGE, window, cx));
    });
    look(window, cx, |_, cx| {
        assert_eq!(page.read(cx).grid.read(cx).editing_value(cx), "2.22");
    });
}

/// 页面还没接 `Commit`（收到了也不回话）时点"下一个月"：点编辑框外面的那一刻这一格已经交出去、停在编辑；
/// 换行集之后编辑框照样收掉，上一个月打的字不挂在新月份的格上，之后怎么按键都不会把它按新月份的（行、列）
/// 交上去；等不到回话的那条记录作废。
#[gpui_kit::test]
fn an_unanswered_commit_does_not_keep_its_text_on_new_rows(cx: &mut TestAppContext) {
    let (window, page) = open(cx);
    configure(&page, window, cx, |page, _, _| page.hold_commits = true);
    edit(&page, window, cx, (3, COL_VILLAGE), "88");
    // 点页面上的按钮（"下一个月"）：鼠标按下的那一刻组件就把这一格交出去了
    look(window, cx, |window, cx| window.click("page-button", cx));
    look(window, cx, |_, cx| {
        assert_eq!(commit_count(&page, cx), 1, "点到编辑框外面：交出一格");
        assert_eq!(
            page.read(cx).grid.read(cx).editing_cell(cx),
            Some((3, COL_VILLAGE)),
            "等页面回话，停在编辑"
        );
    });

    // 按钮的点击处理里换了月份
    configure(&page, window, cx, |page, _, cx| {
        page.stored = next_month_stored();
        page.push_rows(cx);
    });
    look(window, cx, |window, cx| {
        let grid = page.read(cx).grid.read(cx);
        assert_eq!(
            grid.editing_cell(cx),
            None,
            "等不到回话的那一格也收掉：它的文字是上一个月的"
        );
        assert!(
            window
                .try_find(cell_input_id(PREFIX, 3, COL_VILLAGE))
                .is_none(),
            "编辑框不画了"
        );
        // 点按钮并没有把焦点挪到按钮上（光标还在编辑框里）：编辑框收掉之后交回表格
        assert!(
            grid.table_is_focused(window, cx),
            "光标原本在编辑框里：交回表格，方向键和 Ctrl+V 才有去处"
        );
    });
    press(window, cx, "enter");
    press(window, cx, "tab");
    assert_eq!(
        commits(&events(&page, window, cx)),
        1,
        "换行之后不会再把这一格交上去"
    );
    // 等不到回话的记录作废：页面这时要求提交，什么都不交，也不说有在等的
    with_grid(&page, window, cx, |grid, window, cx| {
        grid.request_commit(window, cx)
    });
    look(window, cx, |_, cx| {
        assert_eq!(page.read(cx).grid.read(cx).pending(), None);
    });
    assert_eq!(commits(&events(&page, window, cx)), 1);
    assert_eq!(
        value(&page, window, cx, (3, COL_VILLAGE)),
        "2.22",
        "新月份的这一格没被写"
    );
}

/// 换行之后页面才回话：收下了（写完库交回新数据再裁定）就跳到下一格，下一格的原文从新数据里读；
/// 拦下了（页面先换了行集才说）不恢复编辑框——那一格当作不要了，只把原因留给页面。
#[gpui_kit::test]
fn a_verdict_after_replacing_the_rows_moves_on_or_keeps_only_the_reason(cx: &mut TestAppContext) {
    let (window, page) = open(cx);
    configure(&page, window, cx, |page, _, _| page.hold_commits = true);

    // 收下了：回车交出去的往下走。下一行在新数据里是别的数——下一格的原文得从新数据里读
    edit(&page, window, cx, (5, COL_ATTENDANCE), "77");
    press(window, cx, "enter");
    assert_eq!(commits(&events(&page, window, cx)), 1);
    configure(&page, window, cx, |page, window, cx| {
        page.stored = next_month_stored();
        page.write(&[GridChange {
            row: 5,
            col: COL_ATTENDANCE,
            text: "77".to_string(),
        }]);
        page.push_rows(cx);
        page.grid
            .update(cx, |grid, cx| grid.commit_accepted(window, cx));
    });
    look(window, cx, |window, cx| {
        let grid = page.read(cx).grid.read(cx);
        assert_eq!(
            grid.editing_cell(cx),
            Some((6, COL_ATTENDANCE)),
            "收下之后到下一行同一列"
        );
        assert_eq!(grid.editing_value(cx), "1.11", "下一格的原文从新数据里读");
        assert_eq!(
            window
                .find(cell_input_id(PREFIX, 6, COL_ATTENDANCE))
                .focused(),
            Some(true),
            "光标在下一格的编辑框里"
        );
    });
    // 结束这一格的编辑（文字没改，不交），试拦下的那一条
    with_grid(&page, window, cx, |grid, window, cx| {
        grid.cancel_edit(window, cx)
    });
    assert_eq!(commits(&events(&page, window, cx)), 1);

    // 拦下了：页面先交回行集再回话（拦下时本不该先换行集）。编辑框已经被收掉，不恢复：打的字不要了，只留原因
    edit(&page, window, cx, (2, COL_VILLAGE), "abc");
    press(window, cx, "enter");
    assert_eq!(commits(&events(&page, window, cx)), 2);
    assert_eq!(editing(&page, window, cx), Some((2, COL_VILLAGE)));
    configure(&page, window, cx, |page, _, cx| {
        page.push_rows(cx);
        page.grid
            .update(cx, |grid, cx| grid.commit_rejected("驻村补贴要是金额", cx));
    });
    look(window, cx, |window, cx| {
        let grid = page.read(cx).grid.read(cx);
        assert_eq!(grid.editing_cell(cx), None, "拦下：不恢复编辑框");
        assert_eq!(
            grid.problem().as_deref(),
            Some("驻村补贴要是金额"),
            "原因留给页面显示"
        );
        assert!(
            window
                .try_find(cell_input_id(PREFIX, 2, COL_VILLAGE))
                .is_none(),
            "编辑框不画"
        );
    });
    // 再进这一格：输入框里是库里原来的数，不是刚打的 abc；原因也清了
    with_grid(&page, window, cx, |grid, window, cx| {
        assert!(grid.begin_edit(2, COL_VILLAGE, window, cx));
    });
    look(window, cx, |_, cx| {
        let grid = page.read(cx).grid.read(cx);
        assert_eq!(grid.editing_value(cx), "2.22");
        assert_eq!(grid.problem(), None);
    });
}

/// 换行集和回话隔着两轮（页面没接 `Commit`；或者校验还没做完就换了行集）：等回话的记录在换行的那一轮末尾作废，
/// 事后回话什么都不做——不会把上一个行集的文字恢复到新行集的同一格上，也不会跳进新行集的下一格。
#[gpui_kit::test]
fn a_late_verdict_after_replacing_the_rows_changes_nothing(cx: &mut TestAppContext) {
    let (window, page) = open(cx);
    configure(&page, window, cx, |page, _, _| page.hold_commits = true);

    // "拦下了"来晚了
    edit(&page, window, cx, (2, COL_VILLAGE), "abc");
    press(window, cx, "enter");
    configure(&page, window, cx, |page, _, cx| {
        page.stored = next_month_stored();
        page.push_rows(cx);
    });
    configure(&page, window, cx, |page, _, cx| {
        page.grid
            .update(cx, |grid, cx| grid.commit_rejected("来晚了", cx));
    });
    look(window, cx, |window, cx| {
        let grid = page.read(cx).grid.read(cx);
        assert_eq!(
            grid.editing_cell(cx),
            None,
            "来晚的“拦下了”不把编辑框恢复出来"
        );
        assert_eq!(grid.problem(), None, "原因也不留");
        assert!(
            window
                .try_find(cell_input_id(PREFIX, 2, COL_VILLAGE))
                .is_none()
        );
    });

    // "收下了"来晚了
    edit(&page, window, cx, (5, COL_ATTENDANCE), "77");
    press(window, cx, "enter");
    configure(&page, window, cx, |page, _, cx| page.push_rows(cx));
    configure(&page, window, cx, |page, window, cx| {
        page.grid
            .update(cx, |grid, cx| grid.commit_accepted(window, cx));
    });
    look(window, cx, |_, cx| {
        assert_eq!(
            page.read(cx).grid.read(cx).editing_cell(cx),
            None,
            "来晚的“收下了”不跳进下一格"
        );
    });
}

/// 页面要求提交之后没等裁定、同一轮里就换了行集（切月份）——提交还没出门就没有了去处：组件不再把它发给页面
/// （页面不会拿到一个属于上一套行的 `Commit`），编辑框收掉，上一个月打的字不挂在新月份的格上，也不留原因。
#[gpui_kit::test]
fn a_commit_that_has_not_left_is_dropped_when_the_rows_are_replaced(cx: &mut TestAppContext) {
    let (window, page) = open(cx);
    // 页面要是收到 Commit，当场回"拦下了"
    configure(&page, window, cx, |page, _, _| {
        page.reject_with = Some("驻村补贴要是金额".to_string());
    });
    edit(&page, window, cx, (3, COL_VILLAGE), "abc");
    // 同一轮里：要求提交，紧接着换了月份（页面没等裁定）
    configure(&page, window, cx, |page, window, cx| {
        page.grid
            .update(cx, |grid, cx| grid.request_commit(window, cx));
        page.stored = next_month_stored();
        page.push_rows(cx);
    });
    look(window, cx, |window, cx| {
        let grid = page.read(cx).grid.read(cx);
        assert_eq!(
            grid.editing_cell(cx),
            None,
            "编辑框收掉，不带着上个月的字挂到新月份的格上"
        );
        assert!(
            window
                .try_find(cell_input_id(PREFIX, 3, COL_VILLAGE))
                .is_none(),
            "编辑框不画了"
        );
        assert_eq!(
            grid.cell_display(3, COL_VILLAGE, cx).as_deref(),
            Some("2.22")
        );
        assert_eq!(grid.pending(), None);
        assert_eq!(grid.problem(), None, "没发出去的提交没有裁定，不留原因");
    });
    assert_eq!(
        commits(&events(&page, window, cx)),
        0,
        "属于上一套行的 Commit 不发给页面"
    );
    // 页面照样回话（它并没有收到提交）：什么都不变
    configure(&page, window, cx, |page, window, cx| {
        page.grid
            .update(cx, |grid, cx| grid.commit_rejected("来晚了", cx));
        page.grid
            .update(cx, |grid, cx| grid.commit_accepted(window, cx));
    });
    look(window, cx, |_, cx| {
        let grid = page.read(cx).grid.read(cx);
        assert_eq!(grid.editing_cell(cx), None);
        assert_eq!(grid.problem(), None);
    });
    // 没有编辑框：按键不会把上个月的字写到新月份的头上
    press(window, cx, "enter");
    press(window, cx, "tab");
    assert_eq!(commits(&events(&page, window, cx)), 0);
    assert_eq!(value(&page, window, cx, (3, COL_VILLAGE)), "2.22");
}

/// 同一种写法碰上行数变少（重取名单之后人少了）：编辑中的那一行可能已经不在了。编辑框照样收掉，不会留下一个
/// 指向不存在的格的编辑状态（那样编辑框不画、光标悬空，Ctrl+V 没反应，单击别的格也解不开）。
#[gpui_kit::test]
fn shrinking_the_rows_in_the_same_update_leaves_no_editing_cell_behind(cx: &mut TestAppContext) {
    let (window, page) = open(cx);
    configure(&page, window, cx, |page, _, _| {
        page.reject_with = Some("驻村补贴要是金额".to_string());
    });
    edit(&page, window, cx, (LAST_ROW, COL_VILLAGE), "abc");
    // 同一轮里：要求提交，紧接着换成只有 5 行的行集
    configure(&page, window, cx, |page, window, cx| {
        page.grid
            .update(cx, |grid, cx| grid.request_commit(window, cx));
        page.stored.truncate(5);
        page.dimmed.truncate(5);
        page.push_rows(cx);
    });
    look(window, cx, |window, cx| {
        let grid = page.read(cx).grid.read(cx);
        assert_eq!(grid.row_count(cx), 5, "前提：只剩 5 行");
        assert_eq!(grid.editing_cell(cx), None, "不留指向不存在的格的编辑状态");
        assert!(
            grid.table_is_focused(window, cx),
            "光标在表格上，按键有去处"
        );
    });
    assert_eq!(commits(&events(&page, window, cx)), 0);
    // 选中的格原来在最后一行、现在不在了：选择清掉、报 Move(None)；Ctrl+V 从第一行第一个可编辑的列起铺开
    look(window, cx, |_, cx| {
        let grid = page.read(cx).grid.read(cx);
        assert_eq!(grid.selected_cell(cx), None, "不留下指向不存在的格的选择");
        assert_eq!(
            page.read(cx).events.last(),
            Some(&GridEvent::Move(None)),
            "当前格没有了要告诉页面"
        );
    });
    copy(cx, "7.77\n");
    press(window, cx, "ctrl-v");
    look(window, cx, |_, cx| {
        let pastes: Vec<&GridEvent> = page
            .read(cx)
            .events
            .iter()
            .filter(|event| matches!(event, GridEvent::Paste { .. }))
            .collect();
        assert_eq!(pastes.len(), 1, "Ctrl+V 接得到");
        let GridEvent::Paste { anchor, plan, .. } = pastes[0] else {
            unreachable!()
        };
        assert_eq!(
            *anchor,
            (0, COL_ATTENDANCE),
            "没有选中的格：从第一行第一个可编辑的列起"
        );
        assert_eq!(
            plan.cells,
            vec![GridChange {
                row: 0,
                col: COL_ATTENDANCE,
                text: "7.77".to_string()
            }]
        );
    });

    // 单击一个有效格选得中，没有编辑框；撤销交给页面、Esc 清选择，和平常一样
    look(window, cx, |window, cx| {
        window.click(cell_id(2, COL_VILLAGE), cx)
    });
    look(window, cx, |_, cx| {
        let grid = page.read(cx).grid.read(cx);
        assert_eq!(grid.selected_cell(cx), Some((2, COL_VILLAGE)));
        assert_eq!(grid.editing_cell(cx), None);
    });
    press(window, cx, "ctrl-z");
    look(window, cx, |_, cx| {
        assert_eq!(
            page.read(cx).events.last(),
            Some(&GridEvent::Undo),
            "不在编辑：撤销交给页面"
        );
    });
    press(window, cx, "escape");
    look(window, cx, |_, cx| {
        let grid = page.read(cx).grid.read(cx);
        assert_eq!(
            grid.selected_cell(cx),
            None,
            "不在编辑：Esc 是组件库的清选择"
        );
        assert_eq!(grid.editing_cell(cx), None);
    });
}

/// 光标已经被别处拿走的时候，收掉编辑框不去抢：页面自己把光标清掉（对话框关掉时就是这样，稍后要还给它的
/// 触发按钮）之后收下那一格，光标仍然哪儿都不在。
#[gpui_kit::test]
fn closing_the_editor_does_not_take_focus_back_from_elsewhere(cx: &mut TestAppContext) {
    let (window, page) = open(cx);
    configure(&page, window, cx, |page, _, _| page.hold_commits = true);
    edit(&page, window, cx, (3, COL_VILLAGE), "88");
    with_grid(&page, window, cx, |grid, window, cx| {
        grid.request_commit(window, cx)
    });
    assert_eq!(commits(&events(&page, window, cx)), 1);
    // 页面把光标清掉
    look(window, cx, |window, cx| window.blur(cx));
    look(window, cx, |window, cx| {
        assert!(window.focused(cx).is_none())
    });

    configure(&page, window, cx, |page, window, cx| {
        page.hold_commits = false;
        page.grid
            .update(cx, |grid, cx| grid.commit_accepted(window, cx));
    });
    look(window, cx, |window, cx| {
        let grid = page.read(cx).grid.read(cx);
        assert_eq!(grid.editing_cell(cx), None);
        assert!(window.focused(cx).is_none(), "页面清掉的光标不去抢");
        assert!(!grid.table_is_focused(window, cx));
    });
    assert_eq!(
        commits(&events(&page, window, cx)),
        1,
        "清掉光标（失焦）不重复交"
    );
}

/// 前面的列固定：横向滚动时它们不动，其余列滚走；滚到最右边最后一列露出来、贴着表格的右边缘。
#[gpui_kit::test]
fn the_left_columns_stay_put_while_the_rest_scrolls_sideways(cx: &mut TestAppContext) {
    let (window, page) = open(cx);
    let fixed_before: Vec<Pixels> = look(window, cx, |window, _| {
        (0..FIXED_COLUMNS)
            .map(|col| window.find(header_id(col)).bounds().left())
            .collect()
    });
    assert_eq!(scroll(&page, window, cx), px(0.));
    look(window, cx, |window, _| {
        // 没滚之前最后一列在视野外：表头要么没画、要么不可见
        let last = window.try_find(header_id(LAST_COL));
        assert!(
            last.as_ref().is_none_or(|header| !header.visible()),
            "{last:?}"
        );
    });

    with_grid(&page, window, cx, |grid, _, cx| {
        grid.scroll_to_far_right(cx)
    });
    look(window, cx, |window, cx| {
        let fixed_after: Vec<Pixels> = (0..FIXED_COLUMNS)
            .map(|col| window.find(header_id(col)).bounds().left())
            .collect();
        assert_eq!(fixed_after, fixed_before, "固定列不应跟着滚");
        assert!(f32::from(scrolled(&page, cx)) > 0., "其余列应滚动了");
        assert_eq!(
            page.read(cx).grid.read(cx).visible_columns(cx).end,
            LAST_COL + 1
        );
        let last = window.find(header_id(LAST_COL));
        assert!(last.visible(), "滚到最右边时最后一列应露出来");
        let fourth = window.try_find(header_id(FIXED_COLUMNS));
        assert!(
            fourth.as_ref().is_none_or(|header| !header.visible()),
            "第 4 列应滚出视野：{fourth:?}"
        );
        // 最后一列的右边缘贴着表格的右边缘
        let (last, table) = (last.bounds(), window.find("table").bounds());
        assert!(
            (last.right() - table.right()).abs() <= px(2.),
            "滚到最右边时最后一列应贴着表格右边缘：{last:?} {table:?}"
        );
        // 固定列还在最左边：第一个表头的左边缘就是表格的左边缘
        let first = window.find(header_id(0)).bounds();
        assert_eq!(first.left(), table.left());
    });
}

/// 页面自己画格（"本月计发"的开关、带图标的姓名这类）：姓名那一格画成文字按钮，别的格照默认画法；
/// 按钮点得着；可编辑的列上正在编辑的格不问页面，仍然画编辑框。
#[gpui_kit::test]
fn a_painted_cell_replaces_the_default_rendering(cx: &mut TestAppContext) {
    let (window, page) = open(cx);
    look(window, cx, |window, _| {
        assert!(
            window
                .try_find(ElementId::from(("painted-name", 0usize)))
                .is_none(),
            "页面没说自己画之前没有按钮"
        );
    });
    configure(&page, window, cx, |page, _, cx| {
        page.enable_name_painter(cx)
    });
    look(window, cx, |window, cx| {
        assert!(
            window
                .find(ElementId::from(("painted-name", 0usize)))
                .visible(),
            "姓名格画成了按钮"
        );
        // 别的格照默认画法：读屏读到的还是格里的文字
        assert_eq!(
            window.find(cell_id(0, COL_DEPARTMENT)).label(),
            Some(DEPARTMENTS[0])
        );
        assert_eq!(
            page.read(cx)
                .grid
                .read(cx)
                .cell_display(0, COL_NAME, cx)
                .as_deref(),
            Some("某一")
        );
    });
    look(window, cx, |window, cx| {
        window.click(ElementId::from(("painted-name", 4usize)), cx)
    });
    look(window, cx, |_, cx| {
        assert_eq!(
            page.read(cx).painted_clicks,
            vec![4],
            "按钮点得着，知道点的是哪一行"
        );
    });
    // 正在编辑的格不问页面
    with_grid(&page, window, cx, |grid, window, cx| {
        grid.begin_edit(0, COL_ATTENDANCE, window, cx)
    });
    look(window, cx, |window, _| {
        assert!(
            window
                .find(cell_input_id(PREFIX, 0, COL_ATTENDANCE))
                .visible()
        );
        assert!(
            window
                .find(ElementId::from(("painted-name", 0usize)))
                .visible()
        );
    });
    // 撤掉回调恢复默认画法
    configure(&page, window, cx, |page, _, cx| {
        page.grid.update(cx, |grid, cx| grid.set_painter(None, cx))
    });
    look(window, cx, |window, _| {
        assert!(
            window
                .try_find(ElementId::from(("painted-name", 0usize)))
                .is_none()
        );
    });
}

// ---------------------------------------------------------------------------
// 合计行（小验证第五节）
// ---------------------------------------------------------------------------

/// 合计行画在表格下面：不滚、滚到中间、滚到最右边，每一格都和上面的列对齐；固定列的合计格不动。
#[gpui_kit::test]
fn the_totals_row_stays_aligned_with_the_columns_while_scrolling(cx: &mut TestAppContext) {
    let (window, page) = open(cx);
    configure(&page, window, cx, |page, _, cx| page.show_totals(cx));
    assert_eq!(scroll(&page, window, cx), px(0.));
    look(window, cx, |window, _| {
        let table = window.find("table").bounds();
        let totals = window.find(format!("{PREFIX}-totals")).bounds();
        assert!(
            (totals.top() - table.bottom()).abs() <= px(1.) && totals.left() == table.left(),
            "合计行应紧贴在表格下面、和表格同一条左边：{table:?} {totals:?}"
        );
        assert_totals_line_up(window, "没滚的时候");
    });
    // 滚到中间
    with_grid(&page, window, cx, |grid, _, cx| {
        grid.scroll_to_column(COL_REMARK, cx)
    });
    look(window, cx, |window, cx| {
        assert!(f32::from(scrolled(&page, cx)) > 0., "应滚动了");
        assert!(
            page.read(cx)
                .grid
                .read(cx)
                .visible_columns(cx)
                .contains(&COL_REMARK)
        );
        assert_totals_line_up(window, "滚到中间");
        // 固定列的合计格不动
        assert_eq!(
            window.find(total_id(0)).bounds().left(),
            window.find(header_id(0)).bounds().left()
        );
    });
    // 滚到最右边
    with_grid(&page, window, cx, |grid, _, cx| {
        grid.scroll_to_far_right(cx)
    });
    look(window, cx, |window, _| {
        assert_totals_line_up(window, "滚到最右边")
    });
}

/// 滚到最右边之后的第一帧合计行就得对。组件库要到滚动容器排版时才把超界的偏移夹回来、而且不通知，
/// 合计行在页面的渲染里先画：不自己夹一道，就会按超界的偏移画出一行空的、之后没人再触发重画
/// （2026-12-22 真实窗口最大化后截图看到的；无头测试每步画 5 帧，所以看不出来）。
#[gpui_kit::test]
fn totals_line_up_on_the_first_frame_after_scrolling_far_right(cx: &mut TestAppContext) {
    let (window, page) = open(cx);
    configure(&page, window, cx, |page, _, cx| page.show_totals(cx));
    // 先画几帧：最大偏移是上一帧记下的
    look(window, cx, |_, cx| {
        assert!(
            f32::from(page.read(cx).grid.read(cx).max_horizontal_scroll(cx)) > 0.,
            "表格比窗口宽，应能横向滚动"
        );
    });
    // 窗口变宽之后再滚：最大偏移跟着变，仍然只用一帧
    cx.simulate_window_resize(window, size(px(1600.), px(900.)));
    look(window, cx, |_, cx| {
        assert!(f32::from(page.read(cx).grid.read(cx).max_horizontal_scroll(cx)) > 0.);
    });
    let mut scrolled = px(0.);
    cx.update_window(window, |_, window, cx| {
        page.update(cx, |page, cx| {
            page.grid
                .update(cx, |grid, cx| grid.scroll_to_far_right(cx));
        });
        window.render_frame(cx);
        scrolled = page.read(cx).grid.read(cx).horizontal_scroll(cx);
        assert_totals_line_up(window, "滚到最右边之后的第一帧");
    })
    .expect("窗口还在");
    assert!(f32::from(scrolled) > 0., "应已滚到最右边");
}

/// 1366 宽时表格可视区的右边落在某一列中间：半露的列不画合计（合计的数字比单元格里的长，会露出半个
/// 数字的开头），整列可见的照画；滚进来之后它的合计就出来了。
#[gpui_kit::test]
fn a_half_visible_column_has_no_total(cx: &mut TestAppContext) {
    let (window, page) = open(cx);
    configure(&page, window, cx, |page, _, cx| page.show_totals(cx));
    let half = look(window, cx, |window, _| {
        let table = window.find("table").bounds();
        let mut half = None;
        let mut whole = 0;
        for col in FIXED_COLUMNS..=LAST_COL {
            let Some(header) = window.try_find(header_id(col)) else {
                continue;
            };
            if !header.visible() {
                continue;
            }
            let header = header.bounds();
            if header.right() <= table.right() + px(1.) {
                whole += 1;
                assert!(
                    window.try_find(total_id(col)).is_some(),
                    "整列可见的第 {col} 列应有合计"
                );
            } else {
                assert!(
                    window.try_find(total_id(col)).is_none(),
                    "半露的第 {col} 列不画合计：{header:?} {table:?}"
                );
                half = Some(col);
            }
        }
        assert!(whole >= 5, "整列可见的列太少：{whole}");
        half
    });
    let half = half.expect("1366 宽时应有一列只露出半截");
    // 让它整列滚进视野之后，它的合计就出来了
    with_grid(&page, window, cx, |grid, _, cx| {
        grid.scroll_to_column(half, cx)
    });
    look(window, cx, |window, cx| {
        assert!(
            page.read(cx)
                .grid
                .read(cx)
                .visible_columns(cx)
                .contains(&half)
        );
        let header = window.find(header_id(half)).bounds();
        let table = window.find("table").bounds();
        assert!(
            header.right() <= table.right() + px(1.),
            "滚进来之后整列可见：{header:?} {table:?}"
        );
        assert!(window.find(total_id(half)).visible());
    });
}
