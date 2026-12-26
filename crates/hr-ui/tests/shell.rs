//! 无头界面集成测试（gpui-kit 的 `test-support`）：不开真实窗口，验证外壳和页面的交互逻辑。
//!
//! 覆盖：主题装载与切换、整体布局铺满窗口、左侧菜单的折叠与导航、侧栏折叠成图标栏、
//! 全局搜索跳转并筛选、员工详情的选中与页签、员工列表筛选、数据字典的类型切换与搜索、
//! 表格列宽跟着窗口伸缩（宽窗口铺满、窄窗口保持基准、拖动列边界后记住宽度）。
//! 窗口尺寸取规范约定的 1366 × 768，列宽的用例另用 1680 × 1050 和 1024 × 640。
//!
//! 注意：
//! - 组件事件的订阅回调要等当前这次界面事务结束才触发，
//!   所以"触发事件"与"断言结果"必须拆成两次独立的窗口操作。
//! - 测试框架只登记组件库和本程序显式标记过的元素；左侧菜单的每一项登记成同一个编号，
//!   只能按无障碍名称区分（见 `nav_item`）。

#![cfg(windows)]

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::Duration;

use gpui_kit::component::{Theme, ThemeMode, WindowExt};
use gpui_kit::test::{ElementSnapshot, TestEventExt, TestQueryExt, TestWindowExt};
use gpui_kit::{
    AnyWindowHandle, App, AppContext, ElementId, Entity, MouseButton, Role, TestAppContext, Window,
    WindowAppearance, point, px, size,
};
use hr_app::HrService;
use hr_ui::pages::dictionary::DictionaryPage;
use hr_ui::pages::employees::{DetailTab, EmployeesPage};
use hr_ui::theme::{APPEARANCE_SETTING, Appearance, decode};
use hr_ui::{AppShell, Page, is_dark};

/// 测试数据目录名的前缀，后面是进程号和序号。
const DATA_PREFIX: &str = "hr_sys_ui_";

/// 建一个带编造示例数据的服务，数据写在本用例自己的临时目录里。
///
/// 目录名带进程号和序号。以前运行留下的目录（进程号不是本次的）在 这里顺手清掉；
/// 本次运行的目录数据库文件一直被打开着，删不掉，留给下一次运行清。
fn sample_service() -> Arc<HrService> {
    static NEXT: AtomicU32 = AtomicU32::new(0);
    let mine = format!("{DATA_PREFIX}{}", std::process::id());
    if let Ok(entries) = std::fs::read_dir(std::env::temp_dir()) {
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            if name.starts_with(DATA_PREFIX) && !name.starts_with(&mine) {
                let _ = std::fs::remove_dir_all(entry.path());
            }
        }
    }
    let dir: PathBuf =
        std::env::temp_dir().join(format!("{mine}_{}", NEXT.fetch_add(1, Ordering::Relaxed)));
    let (service, _) = HrService::with_sample(dir, "界面测试").expect("在临时目录里建示例数据");
    service
}

/// 打开一个 1366 × 768 的无头窗口并挂上应用外壳（示例数据）。
fn open_shell(cx: &mut TestAppContext) -> (AnyWindowHandle, Entity<AppShell>) {
    open_shell_sized(cx, 1366., 768.)
}

/// 打开指定尺寸的无头窗口并挂上应用外壳（示例数据）。
fn open_shell_sized(
    cx: &mut TestAppContext,
    width: f32,
    height: f32,
) -> (AnyWindowHandle, Entity<AppShell>) {
    cx.update(hr_ui::init);
    let mut shell = None;
    let window = cx.open_window(size(px(width), px(height)), |window, cx| {
        let view = cx.new(|cx| AppShell::new(sample_service(), Vec::new(), window, cx));
        shell = Some(view.clone());
        gpui_kit::base::Root::new(view, window, cx)
    });
    let shell = shell.expect("the window ran its builder");
    (window.into(), shell)
}

/// 画几帧，让列宽跟上表格的宽度（排版之后才报宽度，列宽变了要再下一帧才画出来）。
fn settle_column_widths(window: &mut Window, cx: &mut App) {
    for _ in 0..4 {
        window.render_frame(cx);
    }
}

/// 各列宽度之和。
fn widths_total(widths: &[gpui_kit::Pixels]) -> f32 {
    widths.iter().map(|width| f32::from(*width)).sum()
}

/// 员工列表各列的基准宽度，与 `pages::employees` 里的列定义一致。
const EMPLOYEE_BASE_WIDTHS: [f32; 9] = [56., 92., 80., 96., 84., 92., 56., 108., 104.];

/// 各列铺满表格时留出的余量（见 `table_fit` 里的同名常量）：铺满之后各列之和比表格宽度少这么多。
const FILL_SLACK: f32 = 2.;

/// 取员工档案页的实体。
fn employees_page(shell: &Entity<AppShell>, cx: &App) -> Entity<EmployeesPage> {
    shell.read(cx).pages().employees.clone()
}

/// 左侧菜单里名称为 `title` 的那一项（一级模块或二级页面）。收起的二级菜单不在其中。
fn nav_item(window: &Window, title: &str) -> Option<ElementSnapshot> {
    window
        .find_all_by_role(Role::TreeItem)
        .into_iter()
        .find(|element| element.label() == Some(title))
}

/// 点左侧菜单里名称为 `title` 的一项。
///
/// 菜单项在测试框架里登记成同一个编号，只能按无障碍名称找到它，再在它的位置上按下、抬起鼠标。
fn click_nav_item(window: &mut Window, title: &str, cx: &mut App) {
    let item = nav_item(window, title).unwrap_or_else(|| panic!("左侧菜单里没有展开的「{title}」"));
    assert!(item.visible(), "左侧菜单的「{title}」不在可见范围内");
    let position = item.bounds().center();
    window.pointer_move(position, None, cx);
    window.pointer_down(position, MouseButton::Left, cx);
    window.pointer_up(position, MouseButton::Left, cx);
}

/// 表格第 `ix` 行（从 0 数）的元素编号，规则来自组件库。
fn table_row(ix: usize) -> ElementId {
    ElementId::from(("row", ix))
}

/// 等侧栏的宽度过渡动画（组件库定为 200ms）走完。无头测试里时钟不会自己走。
fn settle_sidebar_animation(cx: &mut TestAppContext) {
    cx.executor().advance_clock(Duration::from_millis(300));
}

/// 全局搜索框此刻是否持有键盘焦点。
fn search_is_focused(window: &Window) -> bool {
    window.find("global-search").focused().unwrap_or(false)
}

/// 启动后是 HR_SYS 浅色主题，字体和根字号来自主题文件。
#[gpui_kit::test]
fn startup_uses_hr_sys_light_theme(cx: &mut TestAppContext) {
    cx.update(hr_ui::init);

    let theme = cx.update(|cx| Theme::global(cx).clone());
    assert_eq!(theme.mode, ThemeMode::Light);
    assert_eq!(theme.theme_name().as_ref(), "HR_SYS 浅色");
    assert_eq!(theme.font_size, px(14.));
    assert_eq!(theme.font_family.as_ref(), "Microsoft YaHei");
    assert!(!cx.update(|cx| is_dark(cx)));
}

/// 切换主题后在深浅两套之间来回，且两套都是 HR_SYS 自己的主题文件。
#[gpui_kit::test]
fn theme_toggle_switches_between_hr_sys_light_and_dark(cx: &mut TestAppContext) {
    cx.update(hr_ui::init);

    cx.update(hr_ui::toggle_theme);
    assert!(cx.update(|cx| is_dark(cx)));
    let name = cx.update(|cx| Theme::global(cx).theme_name().clone());
    assert_eq!(name.as_ref(), "HR_SYS 深色");

    cx.update(hr_ui::toggle_theme);
    assert!(!cx.update(|cx| is_dark(cx)));
}

/// 标题栏的三个外观按钮（太阳、月亮、跟随系统）：点了就换，选择存进界面设置，
/// 下次启动按存下的来。
#[gpui_kit::test]
fn the_title_bar_buttons_switch_appearance_and_remember_the_choice(cx: &mut TestAppContext) {
    let (window, shell) = open_shell(cx);
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert_eq!(shell.read(cx).appearance(cx), Appearance::Light, "默认浅色");
        window.click("theme-dark", cx);
    });
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert!(is_dark(cx), "点月亮切到深色");
        assert_eq!(shell.read(cx).appearance(cx), Appearance::Dark);
        window.click("theme-system", cx);
    });
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert_eq!(
            shell.read(cx).appearance(cx),
            Appearance::System,
            "可以选跟随系统"
        );
        // 无头窗口的系统外观是浅色，跟随系统就和系统一样
        assert_eq!(
            is_dark(cx),
            window.appearance() == WindowAppearance::Dark,
            "跟随系统时和系统的深浅色一致"
        );
        window.click("theme-light", cx);
    });
    let _unused = cx.update_window(window, |_, _, cx| {
        assert!(!is_dark(cx), "点太阳回到浅色");
        let stored = shell
            .read(cx)
            .service()
            .setting(APPEARANCE_SETTING)
            .expect("读界面设置")
            .expect("外观的选择存进了设置");
        assert_eq!(decode(&stored), Some(Appearance::Light));
    });

    // 选了深色再重新打开外壳（相当于下次启动）：还是深色
    let _unused = cx.update_window(window, |_, window, cx| {
        shell.update(cx, |shell, cx| {
            shell.set_appearance(Appearance::Dark, window, cx)
        });
    });
    let service = cx.update(|cx| Arc::clone(shell.read(cx).service()));
    let mut reopened = None;
    let second = cx.open_window(size(px(1366.), px(768.)), |window, cx| {
        let view = cx.new(|cx| AppShell::new(Arc::clone(&service), Vec::new(), window, cx));
        reopened = Some(view.clone());
        gpui_kit::base::Root::new(view, window, cx)
    });
    let reopened = reopened.expect("the window ran its builder");
    let _unused = cx.update_window(second.into(), |_, _, cx| {
        assert_eq!(
            reopened.read(cx).appearance(cx),
            Appearance::Dark,
            "启动时按存下来的选择"
        );
        assert!(is_dark(cx));
    });
}

/// 整体布局铺满窗口：面包屑栏紧贴标题栏下方，内容区一直到底，分栏卡片撑满高度。
///
/// 横向布局容器默认把子元素纵向居中而不是撑满，内容列一旦缩成内容高度，
/// 面包屑栏就会浮到窗口中部、下面的内容被挤出窗口。
#[gpui_kit::test]
fn layout_fills_the_window(cx: &mut TestAppContext) {
    let (window, shell) = open_shell(cx);
    let banner_shown = cx.read(|cx| shell.read(cx).reminder_banner_shown());
    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);

        let search = window.find("global-search").bounds();
        assert!(
            search.top() >= px(34.) && search.bottom() <= px(86.),
            "搜索框应落在面包屑栏里：{search:?}"
        );

        let page = window.find("page-host").bounds();
        // 首页有到期提醒时，面包屑栏下面多一条提醒横幅，内容区从横幅下方开始
        let content_top = if banner_shown {
            let banner = window.find("reminder-banner-row").bounds();
            assert!(
                banner.top() >= px(86.) && banner.bottom() < px(160.),
                "提醒横幅应紧接在面包屑栏下方，只占一行：{banner:?}"
            );
            banner.bottom()
        } else {
            px(86.)
        };
        assert_eq!(
            page.top(),
            content_top,
            "内容区应紧接在面包屑栏（或提醒横幅）下方"
        );
        assert_eq!(page.left(), px(232.), "内容区应在侧栏右侧");
        assert!(
            page.bottom() > px(740.),
            "内容区应一直铺到状态栏上方：{page:?}"
        );

        // 详情分栏撑满内容区：上面只留页头和筛选条的高度，下面到内容区的内边距为止
        //（首页有提醒横幅时内容区矮一行，所以按内容区自己的高度比，不写死数字）
        let detail = window.find("employee-detail-empty").bounds();
        assert!(
            detail.top() <= page.top() + px(150.) && detail.bottom() >= page.bottom() - px(40.),
            "详情分栏应撑满内容区的高度：{detail:?}，内容区 {page:?}"
        );
    })
    .unwrap();
}

/// 一级菜单可折叠：默认只展开当前页面所在的组，点组名切换展开 / 收起，各组互不影响。
#[gpui_kit::test]
fn sidebar_groups_fold_and_unfold(cx: &mut TestAppContext) {
    let (window, _shell) = open_shell(cx);
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        for group in ["人员信息", "组织与岗位", "工资", "社保", "报表", "系统管理"]
        {
            assert!(nav_item(window, group).is_some(), "一级菜单应有「{group}」");
        }
        assert!(nav_item(window, "劳动合同").is_some(), "当前组的页面应展开");
        assert!(nav_item(window, "数据字典").is_none(), "其他组的页面应收起");

        click_nav_item(window, "系统管理", cx);
    });
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert!(nav_item(window, "数据字典").is_some(), "点组名后应展开");
        assert!(
            nav_item(window, "劳动合同").is_some(),
            "展开别的组不应影响已经展开的组"
        );
        click_nav_item(window, "系统管理", cx);
    });
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert!(nav_item(window, "数据字典").is_none(), "再点组名应收起");
    });
}

/// "组织与岗位"单独是一级菜单（终端用户 2026-12-20 评审提出，使用者 2026-12-21 接受）：
/// 一级项直接就是这一页，不再套一层只有一项的二级菜单；点它进去，面包屑只有一级。
#[gpui_kit::test]
fn organization_is_a_top_level_item_of_its_own(cx: &mut TestAppContext) {
    let (window, shell) = open_shell(cx);
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        // 同名的菜单项只有一个：既是模块名也是页面名，没有重复的一项
        let same_named = window
            .find_all_by_role(Role::TreeItem)
            .into_iter()
            .filter(|item| item.label() == Some("组织与岗位"))
            .count();
        assert_eq!(same_named, 1, "「组织与岗位」只出现一次");
        click_nav_item(window, "组织与岗位", cx);
    });
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert_eq!(
            shell.read(cx).page(),
            Page::Organization,
            "点一级项直接进到这一页"
        );
        let item = nav_item(window, "组织与岗位").expect("一级项还在");
        assert_eq!(item.selected(), Some(true), "当前页面的菜单项应是选中状态");
    });
    assert!(
        Page::Organization.is_whole_group(),
        "面包屑按这个判断只画一级"
    );
    assert_eq!(
        Page::Organization.group_index(),
        Some(1),
        "排在「人员信息」之后"
    );
    assert!(
        !Page::Contracts.is_whole_group() && !Page::Employees.is_whole_group(),
        "别的页面照旧两级"
    );
}

/// 从别的入口（全局搜索、面包屑）跳进一个收起的组，它的二级菜单自动展开。
#[gpui_kit::test]
fn navigating_into_a_folded_group_opens_it(cx: &mut TestAppContext) {
    let (window, shell) = open_shell(cx);
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert!(nav_item(window, "备份与恢复").is_none(), "系统管理默认收起");
        shell.update(cx, |shell, cx| shell.navigate(Page::Backup, cx));
    });
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        let item = nav_item(window, "备份与恢复").expect("跳进来之后组应自动展开");
        assert_eq!(item.selected(), Some(true), "当前页面的菜单项应是选中状态");
    });
}

/// 二期"工资"组登记的四个页面（WP20）：展开后二级里有工资表、薪酬标准、个税资料、
/// 工资规则四项；点"工资规则"进页面后，面包屑可点的"工资"回到工资表。
/// ("社保"组 2026-12-26 起也有页面了，见下面 `social_group_lists_three_pages_and_the_crumbs_lead_home`。)
#[gpui_kit::test]
fn pay_group_lists_four_pages_and_the_crumbs_lead_home(cx: &mut TestAppContext) {
    let (window, shell) = open_shell(cx);
    assert_eq!(
        cx.update(|_| Page::home("工资")),
        Some(Page::Payroll),
        "工资组的首页是工资表，面包屑的第一级因此可点"
    );

    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        click_nav_item(window, "工资", cx);
    });
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        for title in ["工资表", "薪酬标准", "个税资料", "工资规则"] {
            assert!(
                nav_item(window, title).is_some(),
                "「工资」组展开后应有二级「{title}」"
            );
        }
        click_nav_item(window, "工资规则", cx);
    });
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert_eq!(
            shell.read(cx).page(),
            Page::PayRules,
            "点二级进到工资规则页"
        );
        // 面包屑第一级"工资"现在有首页可回（上一条断言验证了 home）。组件库的面包屑
        // 条目不登记测试编号，无头快照里找不到它（AGENTS.md 第 10 节"无头测试只能
        // 找到登记过的元素"），所以按版面常量推位置点击：侧栏 232px、面包屑栏左内边距
        // 20px，x 正好落在"工资"文字的起始处（无头测试里中文字形比真实窗口窄得多，
        // 往右取中点会落空，254 都点不中，这是试出来的）；标题栏下沿 34px、
        // 面包屑栏高 52px 取垂直居中。
        let position = point(px(232. + 20.), px(34. + 52. / 2.));
        window.pointer_move(position, None, cx);
        window.pointer_down(position, MouseButton::Left, cx);
        window.pointer_up(position, MouseButton::Left, cx);
    });
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert_eq!(
            shell.read(cx).page(),
            Page::Payroll,
            "点面包屑的「工资」回到工资表"
        );
    });

    // `Go::SalaryStandard(某人)` 的落点：外壳的 `go` 照 `Go::StatusChange` 的写法调
    // 薪酬标准页的 `pick`。`go` 是外壳的私有方法，现有没有页面发这个请求，
    // 集成测试够不到那个分支；这里验证它的落点——页面收到 `pick` 后把人记下
    // （空壳阶段只记编号，WP27 做成真的选中并筛出这个人的标准）。
    let (id, _) = {
        let employees = cx.update(|cx| shell.read(cx).pages().employees.clone());
        cx.update(|cx| {
            let row = &employees.read(cx).visible_rows()[0];
            (row.id, row.name.clone())
        })
    };
    let standards = cx.update(|cx| shell.read(cx).pages().salary_standards.clone());
    let _unused = cx.update_window(window, |_, window, cx| {
        standards.update(cx, |page, cx| page.pick(id, window, cx));
    });
    assert_eq!(
        cx.update(|cx| standards.read(cx).picked()),
        Some(id),
        "薪酬标准页收到 pick 后应记下这个人"
    );
}

/// 二期第 2 步"社保"组登记的三个页面（2026-12-26）：参保信息、缴费基数、缴费参数；
/// 点"缴费基数"进页面后，面包屑可点的"社保"回到参保信息。此刻三页都还是空壳，
/// 这里只验证导航（页面内容归各界面包自己的测试）。
#[gpui_kit::test]
fn social_group_lists_three_pages_and_the_crumbs_lead_home(cx: &mut TestAppContext) {
    let (window, shell) = open_shell(cx);
    assert_eq!(
        cx.update(|_| Page::home("社保")),
        Some(Page::SocialEnrollment),
        "社保组的首页是参保信息，面包屑的第一级因此可点"
    );

    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        click_nav_item(window, "社保", cx);
    });
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        for title in ["参保信息", "缴费基数", "缴费参数"] {
            assert!(
                nav_item(window, title).is_some(),
                "「社保」组展开后应有二级「{title}」"
            );
        }
        click_nav_item(window, "缴费基数", cx);
    });
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert_eq!(
            shell.read(cx).page(),
            Page::SocialBase,
            "点二级进到缴费基数页"
        );
        // 面包屑第一级"社保"回到首页；位置照上一条测试的推法（侧栏 232px + 左内边距 20px）
        let position = point(px(232. + 20.), px(34. + 52. / 2.));
        window.pointer_move(position, None, cx);
        window.pointer_down(position, MouseButton::Left, cx);
        window.pointer_up(position, MouseButton::Left, cx);
    });
    let _unused = cx.update_window(window, |_, _, cx| {
        assert_eq!(
            shell.read(cx).page(),
            Page::SocialEnrollment,
            "点面包屑的「社保」回到参保信息"
        );
    });
}

/// 默认打开员工档案；展开一个组后点其中的页面，再点另一个已展开组里的页面。
#[gpui_kit::test]
fn sidebar_navigation_switches_pages(cx: &mut TestAppContext) {
    let (window, shell) = open_shell(cx);
    assert_eq!(cx.update(|cx| shell.read(cx).page()), Page::Employees);

    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        click_nav_item(window, "系统管理", cx);
    });
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        click_nav_item(window, "数据字典", cx);
    });
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert_eq!(shell.read(cx).page(), Page::Dictionary);
        assert!(
            window.try_find("dictionary-type-list").is_some(),
            "数据字典页应已显示"
        );
        click_nav_item(window, "劳动合同", cx);
    });
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert_eq!(shell.read(cx).page(), Page::Contracts);
        assert!(
            window.try_find("dictionary-type-list").is_none(),
            "离开后数据字典页应不再显示"
        );
    });
}

/// 点侧栏的折叠按钮：折叠后变成图标栏，各页面直接平铺仍然点得到；再点一次恢复。
#[gpui_kit::test]
fn sidebar_collapses_and_expands(cx: &mut TestAppContext) {
    let (window, shell) = open_shell(cx);
    let expanded_left = cx
        .update_window(window, |_, window, cx| {
            window.render_frame(cx);
            assert!(!shell.read(cx).sidebar_collapsed());
            window.find("page-host").bounds().left()
        })
        .unwrap();

    let _unused = cx.update_window(window, |_, window, cx| window.click("collapse", cx));
    settle_sidebar_animation(cx);
    let collapsed_left = cx
        .update_window(window, |_, window, cx| {
            window.render_frame(cx);
            assert!(shell.read(cx).sidebar_collapsed());
            // 图标栏放不下组名：不显示一级模块，各页面直接平铺
            assert!(nav_item(window, "系统管理").is_none(), "图标栏不显示组名");
            assert!(
                nav_item(window, "数据字典").is_some(),
                "图标栏里各页面应直接可点"
            );
            // 图标按模块分组：模块之间（到期提醒 → 在职人员名册）的空隙，
            // 要比同一个模块里相邻两项（数据字典 → 系统参数）之间的大
            let within = nav_item(window, "系统参数")
                .expect("系统参数")
                .bounds()
                .top()
                - nav_item(window, "数据字典")
                    .expect("数据字典")
                    .bounds()
                    .bottom();
            let between = nav_item(window, "在职人员名册")
                .expect("在职人员名册")
                .bounds()
                .top()
                - nav_item(window, "到期提醒")
                    .expect("到期提醒")
                    .bounds()
                    .bottom();
            assert!(
                between > within,
                "模块之间的空隙应更大：模块间 {between:?}，模块内 {within:?}"
            );
            window.find("page-host").bounds().left()
        })
        .unwrap();
    assert!(
        collapsed_left < expanded_left,
        "折叠后内容区应向左扩展：{collapsed_left} 应小于 {expanded_left}"
    );

    let _unused = cx.update_window(window, |_, window, cx| window.click("collapse", cx));
    settle_sidebar_animation(cx);
    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert!(!shell.read(cx).sidebar_collapsed());
        assert_eq!(
            window.find("page-host").bounds().left(),
            expanded_left,
            "展开后内容区应回到原来的位置"
        );
        assert!(
            nav_item(window, "系统管理").is_some(),
            "展开后一级模块应回来"
        );
    })
    .unwrap();
}

/// 全局搜索框输入工号前缀后回车：跳到员工档案并按关键字筛选。
#[gpui_kit::test]
fn global_search_jumps_to_employees_and_filters(cx: &mut TestAppContext) {
    let (window, shell) = open_shell(cx);
    // 先离开员工档案，才能验证"跳转"
    let _unused = cx.update_window(window, |_, window, cx| {
        shell.update(cx, |shell, cx| shell.navigate(Page::Dictionary, cx));
        window.render_frame(cx);
        assert_eq!(shell.read(cx).page(), Page::Dictionary);

        window.click("global-search", cx);
        window.input("e2021", cx);
        window.press("enter", cx);
    });
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert_eq!(shell.read(cx).page(), Page::Employees);
        let rows = employees_page(&shell, cx).read(cx).visible_rows().to_vec();
        assert_eq!(rows.len(), 2, "工号含 e2021 的应有 2 人");
        assert!(
            rows.iter()
                .all(|row| row.employee_no.to_lowercase().contains("e2021")),
            "应只剩工号匹配的员工"
        );
    });
}

/// 按 Ctrl K 把输入焦点交给全局搜索框：刚打开窗口时、焦点在表格里时都要管用。
#[gpui_kit::test]
fn ctrl_k_focuses_the_global_search(cx: &mut TestAppContext) {
    let (window, _shell) = open_shell(cx);
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert!(!search_is_focused(window), "刚打开时搜索框不应有焦点");
        window.press("ctrl-k", cx);
    });
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert!(search_is_focused(window), "按 Ctrl K 后搜索框应获得焦点");
        // 点表格让焦点离开搜索框，再按一次也要能回来
        window.click(table_row(0), cx);
    });
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert!(!search_is_focused(window), "点表格后焦点应在表格上");
        window.press("ctrl-k", cx);
    });
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert!(search_is_focused(window), "再按 Ctrl K 焦点应回到搜索框");
    });
}

/// 没选中员工时详情区是引导；点表格一行后显示该员工，页签可以切换。
#[gpui_kit::test]
fn selecting_an_employee_shows_the_detail(cx: &mut TestAppContext) {
    let (window, shell) = open_shell(cx);
    let page = cx.update(|cx| employees_page(&shell, cx));
    // 列表按工号排序。无头窗口里表格只画得下前面几行（现在是最多 6 行），所以点第 0 行：
    // 示例里再加工号更靠前的人也不受影响（以前点的是张三丰，前面的人一多他就排到画不出来的位置了）
    let (row_ix, id, name) = cx.update(|cx| {
        let row = &page.read(cx).visible_rows()[0];
        (0usize, row.id, row.name.clone())
    });
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert!(
            window.try_find("employee-detail-empty").is_some(),
            "未选中时应显示引导"
        );
        window.click(table_row(row_ix), cx);
    });
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert_eq!(page.read(cx).selected_id(), Some(id));
        assert_eq!(page.read(cx).visible_rows()[row_ix].name, name);
        assert!(
            window.try_find("employee-detail-empty").is_none(),
            "选中后引导应消失"
        );
        assert!(
            window.try_find("employee-tab-basic").is_some(),
            "选中后默认显示基本信息"
        );
        page.update(cx, |page, cx| page.set_tab(DetailTab::Assessments, cx));
    });
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert!(
            window.try_find("employee-tab-assessments").is_some(),
            "切换页签后应显示考核"
        );
        assert!(
            window.try_find("employee-tab-basic").is_none(),
            "切换页签后基本信息不应再显示"
        );
    });
}

/// 员工档案的筛选：关键字通过服务层生效，清空后回到全部。
#[gpui_kit::test]
fn employees_page_filters_rows(cx: &mut TestAppContext) {
    let (window, shell) = open_shell(cx);
    let page = cx.update(|cx| employees_page(&shell, cx));
    // 没作废的示例员工都在（示例里另有一份已作废的，默认不列）
    let listed = hr_app::sample::listed_count();
    assert_eq!(cx.update(|cx| page.read(cx).visible_rows().len()), listed);

    let _unused = cx.update_window(window, |_, window, cx| {
        page.update(cx, |page, cx| page.search("E2021012", window, cx));
    });
    let _unused = cx.update_window(window, |_, _window, cx| {
        let rows = page.read(cx).visible_rows();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].name, "王小五");
    });

    let _unused = cx.update_window(window, |_, window, cx| {
        page.update(cx, |page, cx| page.search("", window, cx));
    });
    let _unused = cx.update_window(window, |_, _window, cx| {
        assert_eq!(page.read(cx).visible_rows().len(), listed);
    });
}

/// 数据字典：展开所在的组并进入，点一种字典后取值表跟着换，搜索框过滤左侧的类型。
#[gpui_kit::test]
fn dictionary_page_switches_types_and_searches(cx: &mut TestAppContext) {
    let (window, shell) = open_shell(cx);
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        click_nav_item(window, "系统管理", cx);
    });
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        click_nav_item(window, "数据字典", cx);
    });
    let page = cx.update(|cx| shell.read(cx).pages().dictionary.clone());
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        // 点左侧的"人员类别"；再在搜索框里输入，左侧类型列表随之过滤
        window.click("dict-person_category", cx);
        window.click("dictionary-search", cx);
        window.input("人员类别", cx);
    });
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        let page_ref = page.read(cx);
        assert_eq!(page_ref.selected_code(), "person_category");
        assert_eq!(page_ref.visible_items(cx).len(), 3);
        let shown = page_ref.shown_types();
        assert_eq!(shown.len(), 1, "只应剩名称含「人员类别」的字典");
        assert_eq!(shown[0].code, "person_category");
    });
}

/// 窗口最大化之后列表卡片比各列的基准宽度宽得多：多出来的宽度按比例分给各列，正好铺满表格。
///
/// 组件库的列宽是固定像素，不处理的话右侧会空出一大块。
#[gpui_kit::test]
fn wide_window_fills_the_table_with_the_columns(cx: &mut TestAppContext) {
    let (window, shell) = open_shell_sized(cx, 1680., 1050.);
    let page = cx.update(|cx| employees_page(&shell, cx));
    let _unused = cx.update_window(window, |_, window, cx| {
        settle_column_widths(window, cx);

        let table = window.find("table").bounds();
        let widths = page.read(cx).column_widths(cx);
        assert!(
            table.size.width > px(1000.),
            "宽窗口下列表应明显宽于基准宽度之和 772：{table:?}"
        );
        assert!(
            (widths_total(&widths) - (f32::from(table.size.width) - FILL_SLACK)).abs() < 1.,
            "各列之和应等于表格宽度：{widths:?}"
        );
        for (width, base) in widths.iter().zip(EMPLOYEE_BASE_WIDTHS) {
            assert!(
                f32::from(*width) > base,
                "表格比基准宽度之和宽，每一列都应分到一些宽度：{widths:?}"
            );
        }

        // 表头最后一列的右边缘贴着表格的右边缘：既没有留白，也没有多出能横向滚动的部分
        let last_header = window
            .find_all_by_role(Role::ColumnHeader)
            .pop()
            .expect("表头至少有一列");
        let right_gap = f32::from(table.right()) - f32::from(last_header.bounds().right());
        assert!(
            (right_gap - FILL_SLACK).abs() < 1.5,
            "最后一列离表格右边缘差 {right_gap}px"
        );
    });
    let _unused = cx.update_window(window, |_, window, cx| {
        // 没有变化时不再反复重画
        let before = page.read(cx).column_widths(cx);
        settle_column_widths(window, cx);
        let after = page.read(cx).column_widths(cx);
        assert_eq!(before, after, "宽度没变时列宽应保持稳定");
    });
}

/// 窗口比基准宽度之和窄时保持基准宽度，由表格自己横向滚动，列不会被压扁。
#[gpui_kit::test]
fn narrow_window_keeps_the_base_widths(cx: &mut TestAppContext) {
    let (window, shell) = open_shell_sized(cx, 1024., 640.);
    let page = cx.update(|cx| employees_page(&shell, cx));
    let _unused = cx.update_window(window, |_, window, cx| {
        settle_column_widths(window, cx);

        let table = window.find("table").bounds();
        let widths = page.read(cx).column_widths(cx);
        assert!(
            table.size.width < px(716.),
            "窄窗口下列表应窄于基准宽度之和 772：{table:?}"
        );
        for (width, base) in widths.iter().zip(EMPLOYEE_BASE_WIDTHS) {
            assert!(
                (f32::from(*width) - base).abs() < 0.5,
                "窄窗口下应保持基准宽度：{widths:?}"
            );
        }
    });
}

/// 窗口拉宽再还原，列宽跟着变宽再回到原样。
#[gpui_kit::test]
fn resizing_the_window_refits_the_columns(cx: &mut TestAppContext) {
    let (window, shell) = open_shell(cx);
    let page = cx.update(|cx| employees_page(&shell, cx));
    let _unused = cx.update_window(window, |_, window, cx| {
        settle_column_widths(window, cx);
    });
    let original = cx
        .update_window(window, |_, _, cx| page.read(cx).column_widths(cx))
        .unwrap();

    cx.simulate_window_resize(window, size(px(1680.), px(1050.)));
    let _unused = cx.update_window(window, |_, window, cx| {
        settle_column_widths(window, cx);
        let widths = page.read(cx).column_widths(cx);
        let table = window.find("table").bounds();
        assert!(
            widths_total(&widths) > widths_total(&original) + 200.,
            "拉宽窗口后各列应变宽：{widths:?}"
        );
        assert!(
            (widths_total(&widths) - (f32::from(table.size.width) - FILL_SLACK)).abs() < 1.,
            "拉宽后各列之和应等于表格宽度：{widths:?} {table:?}"
        );
    });

    cx.simulate_window_resize(window, size(px(1366.), px(768.)));
    let _unused = cx.update_window(window, |_, window, cx| {
        settle_column_widths(window, cx);
        let widths = page.read(cx).column_widths(cx);
        assert_eq!(widths, original, "还原窗口后列宽应回到原样");
    });
}

/// 拖动列边界之后：被拖的列保持拖出来的宽度，其余各列让位，表格仍然铺满；
/// 之后筛选让表格重画，拖出来的宽度也还在。
#[gpui_kit::test]
fn dragged_column_width_survives_a_refresh(cx: &mut TestAppContext) {
    let (window, shell) = open_shell_sized(cx, 1680., 1050.);
    let page = cx.update(|cx| employees_page(&shell, cx));
    let _unused = cx.update_window(window, |_, window, cx| {
        settle_column_widths(window, cx);
    });
    let before = cx
        .update_window(window, |_, _, cx| page.read(cx).column_widths(cx))
        .unwrap();

    // 把第 0 列右边的把手往右拖 60px。把手在表头单元格右边缘往里 4px 的范围内，测试框架登记不到它，
    // 所以从表头单元格的右边缘起拖
    let _unused = cx.update_window(window, |_, window, cx| {
        let header = window.find_all_by_role(Role::ColumnHeader)[0].bounds();
        let from = point(header.right() - px(2.), header.center().y);
        let to = point(from.x + px(60.), from.y);
        window.drag(from, to, cx);
    });

    let _unused = cx.update_window(window, |_, window, cx| {
        settle_column_widths(window, cx);
        let table = window.find("table").bounds();
        let widths = page.read(cx).column_widths(cx);
        let grown = f32::from(widths[0]) - f32::from(before[0]);
        assert!(
            (grown - 60.).abs() < 1.5,
            "被拖的列应加宽 60px，实际加了 {grown}px"
        );
        assert!(
            (widths_total(&widths) - (f32::from(table.size.width) - FILL_SLACK)).abs() < 1.,
            "拖动后各列之和仍应等于表格宽度：{widths:?}"
        );
        for (width, old) in widths[1..].iter().zip(&before[1..]) {
            assert!(width < old, "其余各列应让出宽度：{widths:?}");
        }
    });

    // 筛选让表格重读列定义，拖出来的宽度不能丢
    let dragged = cx
        .update_window(window, |_, _, cx| page.read(cx).column_widths(cx))
        .unwrap();
    let _unused = cx.update_window(window, |_, window, cx| {
        page.update(cx, |page, cx| page.search("E2021012", window, cx));
    });
    let _unused = cx.update_window(window, |_, window, cx| {
        settle_column_widths(window, cx);
        let widths = page.read(cx).column_widths(cx);
        assert_eq!(widths, dragged, "筛选之后列宽应保持不变");
    });
}

/// 数据字典的取值表也一样：窗口最大化后各列按比例铺满右侧卡片。
#[gpui_kit::test]
fn dictionary_table_fills_its_card_on_a_wide_window(cx: &mut TestAppContext) {
    let (window, shell) = open_shell_sized(cx, 1680., 1050.);
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        click_nav_item(window, "系统管理", cx);
    });
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        click_nav_item(window, "数据字典", cx);
    });
    let page = cx.update(|cx| shell.read(cx).pages().dictionary.clone());
    let _unused = cx.update_window(window, |_, window, cx| {
        settle_column_widths(window, cx);

        let table = window.find("table").bounds();
        let widths = page.read(cx).column_widths(cx);
        let base = [130., 140., 72., 262., 100., 96.];
        assert!(
            table.size.width > px(800.),
            "宽窗口下取值表应宽于基准宽度之和 800：{table:?}"
        );
        assert!(
            (widths_total(&widths) - (f32::from(table.size.width) - FILL_SLACK)).abs() < 1.,
            "各列之和应等于表格宽度：{widths:?}"
        );
        for (width, base) in widths.iter().zip(base) {
            assert!(
                f32::from(*width) > base,
                "每一列都应分到一些宽度：{widths:?}"
            );
        }
    });
}

/// 进入数据字典页。
fn open_dictionary(
    cx: &mut TestAppContext,
    window: AnyWindowHandle,
    shell: &Entity<AppShell>,
) -> Entity<DictionaryPage> {
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        click_nav_item(window, "系统管理", cx);
    });
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        click_nav_item(window, "数据字典", cx);
    });
    cx.update(|cx| shell.read(cx).pages().dictionary.clone())
}

/// 数据字典里新增一个取值：没填名称时就地提示、对话框不关；填了名称保存后取值出现在表里，
/// 其他页面的下拉也能看到它（数据变更登记处通知了员工档案页）。
#[gpui_kit::test]
fn a_dictionary_item_can_be_added_with_inline_validation(cx: &mut TestAppContext) {
    let (window, shell) = open_shell(cx);
    let page = open_dictionary(cx, window, &shell);

    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        page.update(cx, |page, cx| page.select("person_category", cx));
        page.update(cx, |page, cx| page.open_add(window, cx));
    });
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert!(window.has_active_dialog(cx), "点新增应弹出对话框");
        // 名称没填就点保存
        window.click("dict-item-save", cx);
    });
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert!(
            window.has_active_dialog(cx) && window.try_find("dict-item-form").is_some(),
            "有错误时对话框不应关掉"
        );
        window.click("dict-item-name", cx);
        window.input("技术骨干", cx);
        window.click("dict-item-save", cx);
    });
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert!(!window.has_active_dialog(cx), "保存成功后对话框应关掉");
        let items = page.read(cx).visible_items(cx).to_vec();
        let added = items
            .iter()
            .find(|item| item.name == "技术骨干")
            .expect("新取值应出现在取值表里");
        assert!(added.enabled);
        assert_eq!(items.len(), 4);
    });
    // 新取值马上能被别处选用：服务层给下拉的选项里有了它
    let options = cx.update(|cx| {
        shell
            .read(cx)
            .service()
            .dict_options("person_category")
            .expect("读取值选项")
    });
    assert!(
        options.iter().any(|(_, name)| name == "技术骨干"),
        "{options:?}"
    );
    // 操作日志里有这一笔
    let latest = cx.update(|cx| {
        shell
            .read(cx)
            .service()
            .audit_log(None, 1)
            .expect("读操作日志")
            .first()
            .map(|entry| entry.summary.clone())
    });
    assert!(
        latest
            .as_deref()
            .is_some_and(|summary| summary.contains("技术骨干")),
        "最新一条日志应是新增取值：{latest:?}"
    );
}

/// 把一个取值合并到另一个：合并前对话框里写明影响范围，确认后原取值停用、保留的取值不变。
#[gpui_kit::test]
fn a_dictionary_item_can_be_merged_into_another(cx: &mut TestAppContext) {
    let (window, shell) = open_shell(cx);
    let page = open_dictionary(cx, window, &shell);

    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        page.update(cx, |page, cx| page.select("person_category", cx));
        // 人员类别预置了高管、中层、员工三个，顺序即表格顺序；单击第 2 行（中层）
        window.click(table_row(1), cx);
    });
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        page.update(cx, |page, cx| page.open_merge(window, cx));
    });
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert!(
            window.has_active_dialog(cx),
            "合并前应先弹出对话框说明影响范围"
        );
        window.click("dict-merge-confirm", cx);
    });
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert!(!window.has_active_dialog(cx));
        let items = page.read(cx).visible_items(cx).to_vec();
        let middle = items
            .iter()
            .find(|item| item.name == "中层")
            .expect("被合并的取值仍然留在表里");
        assert!(!middle.enabled, "被合并掉的取值应停用");
        assert!(
            items.iter().any(|item| item.name == "高管" && item.enabled),
            "保留的取值照常启用"
        );
    });
    // 合并之前程序自动备了一份备份
    let backups = cx.update(|cx| {
        shell
            .read(cx)
            .service()
            .backups()
            .expect("列备份")
            .into_iter()
            .filter(|backup| backup.name.starts_with("before-merge-"))
            .map(|backup| backup.name)
            .collect::<Vec<_>>()
    });
    assert!(!backups.is_empty(), "合并前应自动备份：{backups:?}");
}
