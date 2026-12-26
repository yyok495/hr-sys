//! WP29 的验收：个税资料页面（`hr_ui::pages::pay::tax_data`，界面分册 2.3、6.2）。
//!
//! 每个用例在自己的临时目录里建一个带编造示例数据的服务（`common::sample_service`）；示例库里现在没有扣除记录、
//! 期初累计数和工资规则，所以每个用例自己造：要事先有的记录经服务层的公开方法写进去，页面上的新增、修改、作废、
//! 导入、期初累计数向导从界面上走。金额全部是编造的，人取示例库里的；月份、人数、行号都不写死，一律按"本月"
//! 往前往后推、按工号和月份找行。
//!
//! 哪些地方跟着系统日期走：相对月份都从"本月"推（[`month_after`]），不写死年月。期初累计数向导的默认截至期是
//! "今天的上一期"，今天是 1 月时是当年的 1 月（`hr_ui::pages::pay::tax_data::default_as_of`），而领域层拒绝"任职受雇月份数
//! 超过截至月份"（`crates/hr-domain/src/tax.rs` 的 `check_opening`）——所以向导的用例里月份数不写死超过 1 月的数：
//! 要么取截至期那个月（[`months_at_cut_off`]），要么取服务层估的默认值。`hr_domain::clock` 没有改日期的入口，
//! "截至期是 1 月也走得通"由 [`the_wizard_also_works_when_the_cut_off_is_january`] 显式把截至期填成 1 月来盖住。
//!
//! 导入用的 Excel 文件由本文件里的小件现写（[`deduction_workbook`]）：`hr-ui` 自己没有能写 Excel 的依赖，服务层也只给
//! 薪酬标准、扣缴端税额两种文件配了公开的写出函数（总纲 3.6），扣除记录的没有；所以这里按 xlsx 的格式手工拼一个
//! 最小的工作簿（不压缩的 ZIP 加几张 XML，内容全是编造的），读它的是服务层平时用的那套读法。
//!
//! 注意（`AGENTS.md` 第 10 节）：组件事件的订阅回调要等当前界面事务结束才触发，所以"触发"和"断言"分成两次
//! 窗口操作；读文件、写入都在后台线程，每一步之后先把后台任务跑完再断言；程序往输入框里填值不发事件，
//! 表单自己的 `fill` / `select_employee` 会顺手清掉上一次的提示。

#![cfg(windows)]

mod common;

use std::path::PathBuf;
use std::sync::Arc;

use gpui_kit::component::WindowExt;
use gpui_kit::test::TestWindowExt;
use gpui_kit::{AnyWindowHandle, App, AppContext, ElementId, TestAppContext, VisualTestContext};
use hr_app::pay::tax_data::{
    FIELD_AMOUNT, FIELD_EMPLOYEE, FIELD_END_MONTH, FIELD_KIND, FIELD_START_MONTH,
    REFERENCE_PARAMS_NOTE, TRACEBACK_HINT,
};
use hr_app::{EmployeeFilter, EmployeeId, HrService};
use hr_domain::dates::YearMonth;
use hr_domain::model::AuditEntry;
use hr_domain::model::codes;
use hr_domain::money::parse_cents;
use hr_domain::pay_model::{
    PayMethod, PayMonth, PeriodStatus, SalaryStandard, SalaryStandardId, StandardSource,
    TaxDeduction, TaxDeductionId, TaxOpening, TaxOpeningId, TaxPeriod,
};
use hr_domain::pay_rule;
use hr_ui::pages::pay::tax_data::{
    FIELD_AS_OF, FIELD_EXTRA, FIELD_INCOME, FIELD_MONTHS, FIELD_SPECIAL, FIELD_TAX, FIELD_YEAR,
    IMPORT_CLOSED_MONTH_NOTE, ImportPreview, OpeningWizard, RecordState, Step, TaxDataPage,
};
use hr_ui::{AppShell, Page};

use common::open_shell_with;

/// 测试数据目录名的前缀。
const PREFIX: &str = "hr_sys_ui_pay_tax_data_";

/// 表头 36px 加两行 44px：表格至少要有这么高才算给数据行留了地方。
const MIN_TABLE_HEIGHT: f32 = 36. + 2. * 44.;

/// 对话框里的表：表头加五行 44px，1366 × 768 下至少要有这么高，才看得下几行。
const MIN_DIALOG_TABLE: f32 = 36. + 5. * 44.;

/// 无头窗口的高度、宽度（1366 × 768）。
const WINDOW_HEIGHT: f32 = 768.;
const WINDOW_WIDTH: f32 = 1366.;

/// 带表格的对话框内容区的高度："窗口高度 − 180px"。
const DIALOG_BODY_HEIGHT: f32 = WINDOW_HEIGHT - 180.;

/// 「扣除项目」字典里预置的几个取值的编码。
const CHILD_EDUCATION: &str = "child_education";
const HOUSING_RENT: &str = "housing_rent";

/// 示例库里没有的工号的前缀：用来造"工号找不到"的行。
const MISSING_NO: &str = "NOPE-";

/// 个税资料页面的实体（测试里到处要传它）。
type TaxData = gpui_kit::Entity<TaxDataPage>;

/// 一个打开着的页面和它周围的东西（窗口、服务、外壳）。
struct Fixture {
    window: AnyWindowHandle,
    service: Arc<HrService>,
    shell: gpui_kit::Entity<AppShell>,
    page: TaxData,
}

/// 打开外壳切到个税资料页。服务的句柄从外壳上拿（和外壳用的是同一个服务）。
///
/// 用的是**空库**（`common::empty_service`）：示例库自带扣除记录和期初累计数（WP39），
/// 页面上"全部人员"的清单、汇总和行数都会把它们数进去，用例从"零数据"开始的断言就对不上了；
/// 场景要的人由各用例经 [`people`] 现登记（登记之后 `touch_hub` 让页面重新取数）。
fn open_tax_data(cx: &mut TestAppContext) -> Fixture {
    let service = common::empty_service(PREFIX);
    cx.update(hr_ui::init);
    let (window, shell) = open_shell_with(Arc::clone(&service), cx);
    let page = cx.update(|cx| {
        let shell = shell.read(cx);
        shell.pages().tax_data.clone()
    });
    let _unused = cx.update_window(window, |_, window, cx| {
        shell.update(cx, |shell, cx| shell.navigate(Page::TaxData, cx));
        window.render_frame(cx);
    });
    Fixture {
        window,
        service,
        shell,
        page,
    }
}

/// 读页面的状态（`TestAppContext` 要经 `update` 进去才能当 `&App` 用）。
fn state<T>(
    page: &TaxData,
    cx: &mut TestAppContext,
    get: impl FnOnce(&TaxDataPage, &App) -> T,
) -> T {
    cx.update(|cx| get(page.read(cx), cx))
}

fn frame(window: AnyWindowHandle, cx: &mut TestAppContext) {
    let _unused = cx.update_window(window, |_, window, cx| window.render_frame(cx));
}

/// 把后台的事跑完，再画三帧（表格、横幅跟着新数据重画）。
fn settle(window: AnyWindowHandle, cx: &mut TestAppContext) {
    cx.executor().run_until_parked();
    for _ in 0..3 {
        frame(window, cx);
    }
}

/// 在窗口里做一件事（画一帧之后）。
fn check<T>(
    window: AnyWindowHandle,
    cx: &mut TestAppContext,
    run: impl FnOnce(&mut gpui_kit::Window, &mut App) -> T,
) -> T {
    let mut found = None;
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        found = Some(run(window, cx));
    });
    found.expect("窗口开着")
}

/// 点页面或对话框上的一个按钮。
fn click(window: AnyWindowHandle, id: &'static str, cx: &mut TestAppContext) {
    let _unused = cx.update_window(window, |_, window, cx| window.click(id, cx));
}

/// 让数据变更登记处通知各页面（测试里直接改了库之后用它）。
fn touch_hub(shell: &gpui_kit::Entity<AppShell>, cx: &mut TestAppContext) {
    cx.update(|cx| {
        shell
            .read(cx)
            .hub()
            .clone()
            .update(cx, |hub, cx| hub.touch(cx))
    });
}

// ---------------------------------------------------------------------------
// 造数据
// ---------------------------------------------------------------------------

/// 本月（系统日期所在的月）。
fn this_month() -> YearMonth {
    PayMonth::of(hr_domain::clock::today()).0
}

/// 本月往后（`plus` 为负是往前）数 `plus` 个月，跨年也对。
fn month_after(plus: i32) -> YearMonth {
    let base = this_month();
    let total = i32::from(base.year) * 12 + i32::from(base.month) - 1 + plus;
    YearMonth::new(
        i16::try_from(total.div_euclid(12)).expect("年份没超范围"),
        i8::try_from(total.rem_euclid(12) + 1).expect("月份没超范围"),
    )
    .expect("年月有效")
}

/// `YYYY-MM`。
fn month_text(month: YearMonth) -> String {
    month.display()
}

/// 税款所属期 `YYYY-MM`。
fn period_of(month: YearMonth) -> TaxPeriod {
    TaxPeriod(month)
}

/// 示例库里的一个人：编号、工号、姓名。
#[derive(Clone)]
struct Person {
    id: EmployeeId,
    employee_no: String,
    name: String,
}

/// 登记几个在岗的新员工作为场景里的人：示例库的示例员工都带着扣除记录和期初累计数（WP39），
/// "还没有个税资料的人"要现登记（工号、姓名、身份证号都是编造的，身份证号用不存在的地址码）。
/// 序号在一个进程里递增，同一个测试里多次调用也不会重号。
fn people(service: &HrService, count: usize) -> Vec<Person> {
    const NAMES: [&str; 5] = ["测试编壬", "测试编癸", "测试编子", "测试编丑", "测试编寅"];
    static NEXT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    // 空库里连单位和部门都没有（页面从零数据开始），先建一套
    if service.departments().expect("部门的清单").is_empty() {
        let mut unit = hr_domain::model::Unit {
            id: hr_domain::model::UnitId(0),
            code: "TSZ".to_string(),
            name: "测试资料单位".to_string(),
            short_name: "测试资料".to_string(),
            sort_order: 0,
            status: hr_domain::model::ItemStatus::Active,
        };
        service.save_unit(&mut unit).expect("建单位");
        let mut department = hr_domain::model::Department {
            id: hr_domain::model::DepartmentId(0),
            unit_id: unit.id,
            parent_id: None,
            code: "TSZA".to_string(),
            name: "测试资料部".to_string(),
            sort_order: 0,
            status: hr_domain::model::ItemStatus::Active,
        };
        service.save_department(&mut department).expect("建部门");
    }
    let department = service
        .departments()
        .expect("部门的清单")
        .into_iter()
        .next()
        .expect("刚建好的部门")
        .id;
    let category = service
        .dict_options(codes::dict::PERSON_CATEGORY)
        .expect("人员类别的取值")
        .into_iter()
        .next()
        .expect("字典里至少有一个启用的人员类别")
        .0;
    (0..count)
        .map(|_| {
            let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            let mut employee = hr_domain::model::Employee::new(hr_domain::model::EmployeeInput {
                employee_no: format!("E2999{:04}", n + 1),
                name: NAMES[(n as usize) % NAMES.len()].to_string(),
                id_number: hr_app::sample::sample_id_number("1992-02-02", "male", 31 + n * 2),
                company_entry_date: Some(
                    hr_domain::dates::parse_day("2021-02-08", "date").expect("日期有效"),
                ),
                first_entry_date: Some(
                    hr_domain::dates::parse_day("2021-02-08", "date").expect("日期有效"),
                ),
                department_id: Some(department),
                category_code: Some(category.clone()),
                employment_status: codes::status::ON_DUTY.to_string(),
                address: "某市某区示例路 2999 号".to_string(),
                emergency_contact_name: "王某某".to_string(),
                emergency_contact_relationship: Some("spouse".to_string()),
                emergency_contact_phone: format!("137{:08}", n + 1),
                ..hr_domain::model::EmployeeInput::default()
            });
            service.save_employee(&mut employee).expect("登记员工");
            let no = employee.input.employee_no.clone();
            let name = employee.input.name.clone();
            Person {
                id: employee.id,
                employee_no: no,
                name,
            }
        })
        .collect()
}

/// 一个人在人员下拉里的那一项："姓名（工号）· 部门"。
fn label_of(service: &HrService, employee: EmployeeId) -> String {
    let row = service
        .employees(&EmployeeFilter {
            include_voided: true,
            ..EmployeeFilter::default()
        })
        .expect("员工的清单")
        .into_iter()
        .find(|row| row.id == employee)
        .expect("这个人在档案里");
    format!("{}（{}）· {}", row.name, row.employee_no, row.department)
}

/// 经服务层登记一条扣除记录（测试里事先造数据用），返回保存后的那一条。金额是编造的。
#[allow(clippy::too_many_arguments)]
fn add_deduction(
    service: &HrService,
    employee: EmployeeId,
    kind: &str,
    amount: &str,
    start: YearMonth,
    end: Option<YearMonth>,
) -> TaxDeduction {
    let mut record = TaxDeduction {
        id: TaxDeductionId(0),
        employee_id: employee,
        kind: kind.to_string(),
        amount_cents: parse_cents(amount)
            .expect("金额写法有效")
            .expect("不是空金额"),
        start_month: period_of(start),
        end_month: end.map(period_of),
        note: String::new(),
        voided: false,
    };
    service
        .save_tax_deduction(&mut record)
        .expect("保存扣除记录");
    record
}

/// 某个人现在的扣除记录（含已作废的）。
fn records_of(service: &HrService, employee: EmployeeId) -> Vec<TaxDeduction> {
    service
        .tax_deductions(Some(employee))
        .expect("这个人的扣除记录")
        .into_iter()
        .map(|row| row.record)
        .collect()
}

/// 操作日志里和扣除记录有关的那几条。
fn deduction_audit(service: &HrService) -> Vec<AuditEntry> {
    service
        .audit_log(None, 200)
        .expect("操作日志")
        .into_iter()
        .filter(|entry| entry.entity_type == codes::entity::TAX_DEDUCTION)
        .collect()
}

/// 操作日志里和期初累计数有关的那几条。
fn opening_audit(service: &HrService) -> Vec<AuditEntry> {
    service
        .audit_log(None, 200)
        .expect("操作日志")
        .into_iter()
        .filter(|entry| entry.entity_type == codes::entity::TAX_OPENING)
        .collect()
}

/// 经服务层登记一段薪酬标准（造已封账月份用）。
fn add_segment(
    service: &HrService,
    employee: EmployeeId,
    from: YearMonth,
    amount: &str,
) -> SalaryStandard {
    let mut standard = SalaryStandard {
        id: SalaryStandardId(0),
        employee_id: employee,
        method: PayMethod::Annual,
        effective_from: from,
        effective_to: None,
        amount_cents: parse_cents(amount)
            .expect("金额写法有效")
            .expect("不是空金额"),
        source: StandardSource::Manual,
        note: String::new(),
        voided: false,
    };
    service
        .save_salary_standard(&mut standard)
        .expect("保存薪酬标准");
    standard
}

/// 把计算要用的参数按参考值填上，从 2020-01 起生效（参考标准那一版也在里面）。
fn fill_rules(service: &HrService) {
    let from = YearMonth::parse("2020-01").expect("生效月份");
    for spec in pay_rule::RULES {
        if let Some(default) = pay_rule::default_value(spec.key) {
            service
                .save_pay_rule(spec.key, from, default, "测试：按参考值填入")
                .expect("保存工资规则");
        }
    }
}

/// 造一个已封账的工资月份（库里一个月份都没有，所以是本月）：给名单里前两个计发的人登记年薪制标准，
/// 按参考值填参数、计算，把算不出来的人标成不计发，然后带着说明封账。返回这个月和其中计发的第一个人。
fn close_this_month(service: &HrService) -> (PayMonth, EmployeeId) {
    // 空库从零开始：先登记两个人（没有标准），建月份时名单规则才带得进人
    let paid: Vec<EmployeeId> = people(service, 2)
        .into_iter()
        .map(|person| person.id)
        .collect();
    let month = service.next_period_defaults().expect("预填值").month;
    let pay_date = hr_domain::dates::parse_day(&format!("{}-15", month.display()), "date")
        .expect("发放日期有效");
    service
        .create_period(month, pay_date, Some(TaxPeriod::of(pay_date)))
        .expect("新建月份");
    assert_eq!(paid.len(), 2, "名单里至少有两个人计发");
    for employee in &paid {
        add_segment(service, *employee, month_after(-12), "180000.00");
    }
    fill_rules(service);
    // 登记的标准和取名单时的口径可能不一样：按服务层的规矩重新取一次名单
    service.refresh_members(month).expect("重新取名单");
    service.calculate_payroll(month).expect("计算");
    let view = service.payroll(month).expect("工资表");
    let other = service
        .dict_options(codes::dict::PAY_OFF_REASON)
        .expect("不计发原因的取值")
        .into_iter()
        .find(|(code, _)| code == "other")
        .map(|(code, _)| code)
        .expect("字典里有「其他」");
    for problem in &view.problems {
        service
            .set_included(month, problem.employee, false, &other, "")
            .expect("算不出来的人不计发");
    }
    service.calculate_payroll(month).expect("重算");
    service
        .close_period(
            month,
            view.period.planned_pay_date,
            "测试：拿不到扣缴端的数",
        )
        .expect("封账");
    assert_eq!(
        service.payroll(month).expect("工资表").period.status,
        PeriodStatus::Closed
    );
    (month, paid[0])
}

// ---------------------------------------------------------------------------
// 最小的工作簿（给导入用；内容全是编造的）
// ---------------------------------------------------------------------------

/// CRC-32（ZIP 用的那一种）。
fn crc32(bytes: &[u8]) -> u32 {
    let mut crc = u32::MAX;
    for &byte in bytes {
        crc ^= u32::from(byte);
        for _ in 0..8 {
            crc = if crc & 1 == 1 {
                (crc >> 1) ^ 0xEDB8_8320
            } else {
                crc >> 1
            };
        }
    }
    !crc
}

/// ZIP 里的一个条目（不压缩的"存储"方式）：本地文件头加内容，中央目录的那一项追加到 `central`。
fn zip_entry(offset: &mut u32, central: &mut Vec<u8>, name: &str, content: &[u8]) -> Vec<u8> {
    let crc = crc32(content);
    let size = u32::try_from(content.len()).expect("文件不大");
    let name_len = u16::try_from(name.len()).expect("名字不长");
    let mut local = Vec::new();
    local.extend_from_slice(&0x0403_4b50_u32.to_le_bytes());
    local.extend_from_slice(&20_u16.to_le_bytes());
    local.extend_from_slice(&0_u16.to_le_bytes());
    local.extend_from_slice(&0_u16.to_le_bytes());
    local.extend_from_slice(&0_u16.to_le_bytes());
    local.extend_from_slice(&0x0021_u16.to_le_bytes());
    local.extend_from_slice(&crc.to_le_bytes());
    local.extend_from_slice(&size.to_le_bytes());
    local.extend_from_slice(&size.to_le_bytes());
    local.extend_from_slice(&name_len.to_le_bytes());
    local.extend_from_slice(&0_u16.to_le_bytes());
    local.extend_from_slice(name.as_bytes());
    let mut entry = local;
    entry.extend_from_slice(content);

    central.extend_from_slice(&0x0201_4b50_u32.to_le_bytes());
    central.extend_from_slice(&20_u16.to_le_bytes());
    central.extend_from_slice(&20_u16.to_le_bytes());
    central.extend_from_slice(&0_u16.to_le_bytes());
    central.extend_from_slice(&0_u16.to_le_bytes());
    central.extend_from_slice(&0_u16.to_le_bytes());
    central.extend_from_slice(&0x0021_u16.to_le_bytes());
    central.extend_from_slice(&crc.to_le_bytes());
    central.extend_from_slice(&size.to_le_bytes());
    central.extend_from_slice(&size.to_le_bytes());
    central.extend_from_slice(&name_len.to_le_bytes());
    central.extend_from_slice(&0_u16.to_le_bytes());
    central.extend_from_slice(&0_u16.to_le_bytes());
    central.extend_from_slice(&0_u16.to_le_bytes());
    central.extend_from_slice(&0_u16.to_le_bytes());
    central.extend_from_slice(&0_u32.to_le_bytes());
    central.extend_from_slice(&offset.to_le_bytes());
    central.extend_from_slice(name.as_bytes());
    *offset += u32::try_from(entry.len()).expect("文件不大");
    entry
}

/// 几个文件打成一个 ZIP：每个条目依次排下去，末尾是中央目录和它的结束记录。
fn zip_file(entries: &[(&str, &str)]) -> Vec<u8> {
    let mut out = Vec::new();
    let mut central = Vec::new();
    let mut offset = 0_u32;
    for (name, content) in entries {
        out.extend(zip_entry(
            &mut offset,
            &mut central,
            name,
            content.as_bytes(),
        ));
    }
    let count = u16::try_from(entries.len()).expect("条目不多");
    let central_size = u32::try_from(central.len()).expect("目录不大");
    out.extend_from_slice(&central);
    out.extend_from_slice(&0x0605_4b50_u32.to_le_bytes());
    out.extend_from_slice(&0_u16.to_le_bytes());
    out.extend_from_slice(&0_u16.to_le_bytes());
    out.extend_from_slice(&count.to_le_bytes());
    out.extend_from_slice(&count.to_le_bytes());
    out.extend_from_slice(&central_size.to_le_bytes());
    out.extend_from_slice(&offset.to_le_bytes());
    out.extend_from_slice(&0_u16.to_le_bytes());
    out
}

/// XML 文本里要转义的几个字符。
fn xml_text(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

/// 工作表：第一张，表头在第一行，每一格都是文字（内联字符串，不另建共享字符串表）。
fn sheet_xml(rows: &[Vec<&str>]) -> String {
    let mut xml = String::from(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><sheetData>"#,
    );
    for (row_ix, row) in rows.iter().enumerate() {
        let number = row_ix + 1;
        xml.push_str(&format!(r#"<row r="{number}">"#));
        for (col_ix, cell) in row.iter().enumerate() {
            let column = char::from(b'A' + u8::try_from(col_ix).expect("列不多"));
            xml.push_str(&format!(
                r#"<c r="{column}{number}" t="inlineStr"><is><t>{}</t></is></c>"#,
                xml_text(cell)
            ));
        }
        xml.push_str("</row>");
    }
    xml.push_str("</sheetData></worksheet>");
    xml
}

/// 写一个编造的扣除记录导入文件（`.xlsx`，第一张工作表、表头在第 1 行），返回它的位置。
/// `rows` 的每一行按"工号、姓名、扣除项目、每月金额（元）、起始、结束、备注"的顺序给（每格一个文字）。
fn deduction_workbook(file_name: &str, rows: &[Vec<String>]) -> PathBuf {
    let mut all: Vec<Vec<&str>> = vec![vec![
        "工号",
        "姓名",
        "扣除项目",
        "每月金额（元）",
        "起始",
        "结束",
        "备注",
    ]];
    all.extend(
        rows.iter()
            .map(|row| row.iter().map(String::as_str).collect::<Vec<_>>()),
    );
    let workbook = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><workbook xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships"><sheets><sheet name="扣除记录" sheetId="1" r:id="rId1"/></sheets></workbook>"#;
    let workbook_rels = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/worksheet" Target="worksheets/sheet1.xml"/></Relationships>"#;
    let types = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/xl/workbook.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.sheet.main+xml"/><Override PartName="/xl/worksheets/sheet1.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.worksheet+xml"/></Types>"#;
    let root_rels = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="xl/workbook.xml"/></Relationships>"#;
    let bytes = zip_file(&[
        ("[Content_Types].xml", types),
        ("_rels/.rels", root_rels),
        ("xl/workbook.xml", workbook),
        ("xl/_rels/workbook.xml.rels", workbook_rels),
        ("xl/worksheets/sheet1.xml", &sheet_xml(&all)),
    ]);
    let dir = std::env::temp_dir().join(format!("{PREFIX}{}_files", std::process::id()));
    std::fs::create_dir_all(&dir).expect("建临时目录");
    let path = dir.join(file_name);
    std::fs::write(&path, bytes).expect("写出导入文件");
    path
}

// ---------------------------------------------------------------------------
// 从页面上操作
// ---------------------------------------------------------------------------

/// 往此刻打开的新增 / 修改对话框里填一项：`employee` 有值就先选这个人，`field` 非空就填那一栏。
fn fill(
    window: AnyWindowHandle,
    page: &TaxData,
    employee: Option<EmployeeId>,
    field: &'static str,
    value: &str,
    cx: &mut TestAppContext,
) {
    let _unused = cx.update_window(window, |_, window, cx| {
        let form = page.read(cx).form().expect("对话框开着").clone();
        form.update(cx, |form, cx| {
            if let Some(employee) = employee {
                form.select_employee(employee, window, cx);
            }
            if !field.is_empty() {
                form.fill(field, value, window, cx);
            }
        });
    });
}

/// 一次把对话框要填的几项都填上。"往输入框里打字"和"点保存"要分成两次窗口操作，所以这里不点保存。
fn fill_all(
    window: AnyWindowHandle,
    page: &TaxData,
    items: &[(Option<EmployeeId>, &'static str, &str)],
    cx: &mut TestAppContext,
) {
    for (employee, field, value) in items {
        fill(window, page, *employee, field, value, cx);
    }
    settle(window, cx);
}

/// 此刻对话框里某个字段的问题说明。
fn problem_of(page: &TaxData, field: &'static str, cx: &mut TestAppContext) -> Option<String> {
    state(page, cx, |page, cx| {
        page.form().expect("对话框开着").read(cx).problem_of(field)
    })
}

/// 此刻写在对话框最下面的那条问题。
fn general_problem(page: &TaxData, cx: &mut TestAppContext) -> Option<String> {
    state(page, cx, |page, cx| {
        page.form()
            .expect("对话框开着")
            .read(cx)
            .general_problem()
            .map(str::to_string)
    })
}

/// 此刻选中的那一条的编号。
fn selected_id(page: &TaxData, cx: &mut TestAppContext) -> Option<TaxDeductionId> {
    state(page, cx, |page, _| {
        page.selected_row().map(|row| row.record.id)
    })
}

/// 最近一次打开的期初累计数向导。
fn wizard_of(page: &TaxData, cx: &mut TestAppContext) -> gpui_kit::Entity<OpeningWizard> {
    state(page, cx, |page, _| {
        page.opening_wizard().expect("向导开着").clone()
    })
}

/// 读对话框里的状态（表单、预览、向导都一样）。
fn read<T, V: 'static>(
    view: &gpui_kit::Entity<V>,
    cx: &mut TestAppContext,
    get: impl FnOnce(&V, &App) -> T,
) -> T {
    cx.update(|cx| get(view.read(cx), cx))
}

/// 点"新增…"，打开对话框。
fn open_add(window: AnyWindowHandle, cx: &mut TestAppContext) {
    click(window, "tax-add", cx);
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert!(window.has_active_dialog(cx), "新增在对话框里");
    });
}

/// 点对话框里的"保存"，回来之后对话框还开着（有就地提示）。
fn save_and_stay(window: AnyWindowHandle, cx: &mut TestAppContext) {
    click(window, "tax-save", cx);
    settle(window, cx);
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert!(window.has_active_dialog(cx), "有问题时对话框不关");
    });
}

/// 点对话框里的"保存"，回来之后对话框已经关掉。
fn save_and_close(window: AnyWindowHandle, page: &TaxData, cx: &mut TestAppContext) {
    click(window, "tax-save", cx);
    settle(window, cx);
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert!(
            !window.has_active_dialog(cx),
            "保存成功之后对话框关掉：{:?}",
            page.read(cx)
                .form()
                .and_then(|form| form.read(cx).general_problem().map(str::to_string))
        );
    });
    assert!(state(page, cx, |page, _| page.form().is_none()));
}

/// 出错说明要真的画出来、紧挨着画在控件下面（只查表单内部的状态发现不了"记下了却没画出来"）。
fn assert_problem_under(
    window: &gpui_kit::Window,
    problem: &'static str,
    control: &'static str,
    what: &str,
) {
    assert_problem_below(window, problem, control, 16., what);
}

/// 同 [`assert_problem_under`]，允许说明和控件之间隔着几行（金额栏下面还有一句核对提醒）。
fn assert_problem_below(
    window: &gpui_kit::Window,
    problem: &'static str,
    control: &'static str,
    max_gap: f32,
    what: &str,
) {
    let line = window.find(problem).bounds();
    let target = window.find(control).bounds();
    assert!(
        line.top() >= target.bottom() && line.top() - target.bottom() <= gpui_kit::px(max_gap),
        "{what}：出错说明应画在控件下面：控件 {target:?}，说明 {line:?}"
    );
    assert!(
        line.left() >= target.left() - gpui_kit::px(1.)
            && line.left() - target.left() <= gpui_kit::px(4.),
        "{what}：出错说明应和控件左缘对齐：控件 {target:?}，说明 {line:?}"
    );
}

/// 关掉此刻打开着的对话框（取消；带表格的对话框自己的取消键另算）。
fn cancel_dialog(window: AnyWindowHandle, cx: &mut TestAppContext) {
    click(window, "dialog-cancel", cx);
    settle(window, cx);
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert!(!window.has_active_dialog(cx), "取消之后对话框关掉");
    });
}

/// 在表里点第 `row` 行。
fn click_row(window: AnyWindowHandle, row: usize, cx: &mut TestAppContext) {
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        window.click(ElementId::from(("row", row)), cx);
    });
    settle(window, cx);
}

// ---------------------------------------------------------------------------
// 列表、新增、修改、作废
// ---------------------------------------------------------------------------

/// 示例库里还没有扣除记录：卡片中间是空状态和引导，没有表格和底部操作行；页头、汇总、筛选行、右上的三个按钮都在。
#[gpui_kit::test]
fn an_empty_page_shows_the_empty_state_and_the_entries(cx: &mut TestAppContext) {
    let f = open_tax_data(cx);
    assert!(
        f.service
            .tax_deductions(None)
            .expect("扣除记录的清单")
            .is_empty(),
        "示例库里现在没有扣除记录"
    );
    settle(f.window, cx);
    let page = &f.page;
    assert_eq!(
        state(page, cx, |page, _| page.subtitle()),
        "专项附加扣除和其他扣除按人、按月登记，起止月份按税款所属期填；期初累计数只在启用时用一次。"
    );
    assert_eq!(state(page, cx, |page, _| page.summary_text()), "共 0 条");
    assert_eq!(
        state(page, cx, |page, cx| page.person_pick_label(cx)),
        "全部人员"
    );
    assert!(state(page, cx, |page, _| page.load_error().map(str::to_string)).is_none());
    assert!(state(page, cx, |page, _| page.hints().is_empty()));
    check(f.window, cx, |window, _| {
        for id in [
            "tax-title",
            "tax-subtitle",
            "tax-summary",
            "tax-empty",
            "tax-person",
        ] {
            assert!(window.find(id).visible(), "{id} 要画出来");
        }
        for id in ["tax-add", "tax-import", "tax-opening"] {
            let button = window.find(id);
            assert!(button.visible(), "{id} 要画出来：{button:?}");
            assert_ne!(button.disabled(), Some(true), "{id} 要能点");
        }
        assert!(
            window.try_find("tax-footer").is_none(),
            "没有可列的记录时不画底部操作行"
        );
        assert!(window.try_find("tax-reference-note").is_none());
        assert!(window.try_find("tax-banner-traceback").is_none());
        assert!(window.find_all("table").is_empty(), "空状态没有表格");
    });
}

/// 新增：空着就保存四项就地提示、对话框不关；金额不是数、是负数，月份认不出，结束早于起始各就地提示；填对了保存，
/// 列表更新、接着选中刚保存的那一条。修改：人员一栏只读，改了金额和结束月份列表跟着变。按人筛选只列这个人的。
/// 作废：要原因，确认框列出影响范围（不写金额）；作废后那一条留在列表里（已作废）、不能再改，日志里有原因。
#[gpui_kit::test]
fn a_deduction_can_be_added_edited_and_voided(cx: &mut TestAppContext) {
    let f = open_tax_data(cx);
    let who = people(&f.service, 3);
    let (first, second, third) = (&who[0], &who[1], &who[2]);
    let (window, page) = (f.window, &f.page);
    // 事先：第一个人有一条子女教育，自 13 个月前起一直有效
    let existing = add_deduction(
        &f.service,
        first.id,
        CHILD_EDUCATION,
        "2000.00",
        month_after(-13),
        None,
    );
    touch_hub(&f.shell, cx);
    settle(window, cx);
    assert_eq!(state(page, cx, |page, _| page.rows().len()), 1);
    assert_eq!(state(page, cx, |page, _| page.summary_text()), "共 1 条");
    assert_eq!(
        state(page, cx, |page, _| page.row_state(0)),
        Some(RecordState::Current)
    );
    check(window, cx, |window, _| {
        // 没选中时"作废…""修改…"都是灰的；参考标准那行小字、底部操作行都在
        for id in ["tax-void", "tax-edit"] {
            assert_eq!(
                window.find(id).disabled(),
                Some(true),
                "{id} 没选中时不能点"
            );
        }
        assert!(window.find("tax-reference-note").visible());
        assert!(window.find("tax-footer").visible());
        assert!(window.try_find("tax-empty").is_none());
    });

    // 点"新增…"：人员、扣除项目都停在"请选择"，别的都空着
    open_add(window, cx);
    check(window, cx, |window, cx| {
        let form = page.read(cx).form().expect("对话框开着").clone();
        let form = form.read(cx);
        assert!(form.is_new());
        assert_eq!(form.selected_employee(cx), None, "新增时人员停在请选择");
        assert_eq!(form.kind_code(cx), None, "扣除项目停在请选择，不替人选");
        assert_eq!(form.amount_text(cx), "");
        for id in [
            "tax-form",
            "tax-period-note",
            "tax-employee",
            "tax-kind",
            "tax-amount",
            "tax-amount-hint",
            "tax-from",
            "tax-to",
            "tax-note",
            "tax-save",
            "dialog-cancel",
        ] {
            assert!(window.find(id).visible(), "{id} 要画出来");
        }
        // 对话框里的按钮在窗口里够得着
        let save = window.find("tax-save").bounds();
        assert!(
            f32::from(save.bottom()) <= WINDOW_HEIGHT,
            "保存按钮伸出了窗口：{save:?}"
        );
    });

    // 什么都不填就点"保存"：四项就地提示，对话框不关，什么都没写
    save_and_stay(window, cx);
    check(window, cx, |window, _| {
        assert_problem_under(window, "tax-employee-problem", "tax-employee", "人员");
        assert_problem_under(window, "tax-kind-problem", "tax-kind", "扣除项目");
        assert_problem_below(window, "tax-amount-problem", "tax-amount", 96., "每月金额");
        assert_problem_under(window, "tax-from-problem", "tax-from", "起始月份");
    });
    assert_eq!(
        problem_of(page, FIELD_EMPLOYEE, cx).as_deref(),
        Some("请选择人员")
    );
    assert_eq!(
        problem_of(page, FIELD_KIND, cx).as_deref(),
        Some("请选择扣除项目")
    );
    assert_eq!(
        problem_of(page, FIELD_AMOUNT, cx).as_deref(),
        Some("请填写每月金额")
    );
    assert_eq!(
        problem_of(page, FIELD_START_MONTH, cx).as_deref(),
        Some("请填写起始月份")
    );
    assert_eq!(
        f.service.tax_deductions(None).expect("清单").len(),
        1,
        "没写进去"
    );

    // 金额不是数、起始认不出（起始认不出时没法比先后，结束月份不另报）
    let bad_month = format!("{}-13", i32::from(this_month().year) + 1);
    fill_all(
        window,
        page,
        &[
            (Some(second.id), "", ""),
            (None, FIELD_KIND, HOUSING_RENT),
            (None, FIELD_AMOUNT, "abc"),
            (None, FIELD_START_MONTH, &bad_month),
        ],
        cx,
    );
    save_and_stay(window, cx);
    check(window, cx, |window, _| {
        assert_problem_below(window, "tax-amount-problem", "tax-amount", 96., "每月金额");
        assert_problem_under(window, "tax-from-problem", "tax-from", "起始月份");
        assert!(window.try_find("tax-to-problem").is_none());
    });
    let amount_problem = problem_of(page, FIELD_AMOUNT, cx).expect("金额的问题");
    assert!(amount_problem.contains("不是金额"), "{amount_problem}");
    assert!(
        problem_of(page, FIELD_START_MONTH, cx)
            .is_some_and(|problem| problem.contains("起始月份要写成")),
        "认不出的月份照 FormReader 的说法"
    );
    assert_eq!(problem_of(page, FIELD_END_MONTH, cx), None);
    assert_eq!(problem_of(page, FIELD_EMPLOYEE, cx), None, "选了人就不再报");
    assert_eq!(problem_of(page, FIELD_KIND, cx), None);
    assert_eq!(
        general_problem(page, cx),
        None,
        "界面自己查出来的问题都挂在字段下面"
    );

    // 起始改对了、结束早于起始：报在结束月份上
    fill_all(
        window,
        page,
        &[
            (None, FIELD_START_MONTH, &month_text(month_after(-2))),
            (None, FIELD_END_MONTH, &month_text(month_after(-9))),
        ],
        cx,
    );
    save_and_stay(window, cx);
    check(window, cx, |window, _| {
        assert_problem_under(window, "tax-to-problem", "tax-to", "结束月份");
        assert!(
            window.try_find("tax-from-problem").is_none(),
            "起始改对了，那一栏不再报"
        );
    });
    assert_eq!(
        problem_of(page, FIELD_END_MONTH, cx).as_deref(),
        Some("结束月份不能早于起始月份")
    );
    assert_eq!(problem_of(page, FIELD_START_MONTH, cx), None);
    assert!(
        problem_of(page, FIELD_AMOUNT, cx).is_some_and(|problem| problem.contains("不是金额")),
        "金额还是 abc，照旧报"
    );

    // 改成负数：只有金额报
    fill_all(
        window,
        page,
        &[
            (None, FIELD_AMOUNT, "-5"),
            (None, FIELD_START_MONTH, &month_text(month_after(-2))),
            (None, FIELD_END_MONTH, ""),
        ],
        cx,
    );
    save_and_stay(window, cx);
    assert_eq!(
        problem_of(page, FIELD_AMOUNT, cx).as_deref(),
        Some("金额不能是负数")
    );
    assert_eq!(problem_of(page, FIELD_START_MONTH, cx), None);
    assert_eq!(problem_of(page, FIELD_END_MONTH, cx), None);

    // 填对了保存
    fill(window, page, None, FIELD_AMOUNT, "1500.00", cx);
    fill(window, page, None, "note", "测试：编造的租金", cx);
    settle(window, cx);
    assert_eq!(
        problem_of(page, FIELD_AMOUNT, cx),
        None,
        "改对了的那一栏提示清掉"
    );
    save_and_close(window, page, cx);
    let added = records_of(&f.service, second.id);
    assert_eq!(added.len(), 1);
    let added = &added[0];
    assert_ne!(added.id, existing.id);
    assert_eq!(added.kind, HOUSING_RENT);
    assert_eq!(added.amount_cents, 150_000);
    assert_eq!(added.start_month, period_of(month_after(-2)));
    assert_eq!(added.end_month, None, "结束空着是一直有效");
    assert_eq!(added.note, "测试：编造的租金");
    // 列表：两行；按工号排；保存之后接着选中刚保存的那一条
    assert_eq!(state(page, cx, |page, _| page.shown().len()), 2);
    assert_eq!(state(page, cx, |page, _| page.summary_text()), "共 2 条");
    let added_row = state(page, cx, |page, _| page.row_of(added.id)).expect("在表里");
    let existing_row = state(page, cx, |page, _| page.row_of(existing.id)).expect("在表里");
    assert_ne!(added_row, existing_row);
    assert_eq!(
        state(page, cx, |page, _| page.row_state(added_row)),
        Some(RecordState::Current)
    );
    assert_eq!(
        selected_id(page, cx),
        Some(added.id),
        "保存之后接着选中刚保存的那一条"
    );
    assert!(
        state(page, cx, |page, _| page.hints().is_empty()),
        "没有参考标准的一版，不提醒"
    );
    check(window, cx, |window, _| {
        assert!(window.try_find("tax-banner-traceback").is_none());
        assert_eq!(
            window.find(ElementId::from(("row", added_row))).selected(),
            Some(true),
            "表里选中的是新保存的那一行"
        );
    });
    // 日志：登记了一条，写明是谁、哪种扣除、自哪一期起，不写金额
    let audits = deduction_audit(&f.service);
    let entry = audits
        .iter()
        .find(|entry| entry.action == codes::audit::REGISTER)
        .expect("登记的日志");
    assert!(entry.summary.contains(&second.name), "{}", entry.summary);
    assert!(entry.summary.contains("住房租金"), "{}", entry.summary);
    assert!(
        entry.summary.contains(&month_after(-2).display()),
        "{}",
        entry.summary
    );
    assert!(
        !entry.summary.contains("1500") && !entry.summary.contains("1,500"),
        "日志不写金额：{}",
        entry.summary
    );

    // 修改：人员一栏只读，带原来的值
    click(window, "tax-edit", cx);
    check(window, cx, |window, cx| {
        window.render_frame(cx);
        assert!(window.has_active_dialog(cx));
        assert_eq!(
            window.find("tax-employee").disabled(),
            Some(true),
            "修改时人员不可改"
        );
        let form = page.read(cx).form().expect("对话框开着").clone();
        let form = form.read(cx);
        assert!(!form.is_new());
        assert_eq!(form.selected_employee(cx), Some(second.id));
        assert_eq!(form.kind_code(cx).as_deref(), Some(HOUSING_RENT));
        assert_eq!(form.amount_text(cx), "1500.00", "带原来的金额");
    });
    cancel_dialog(window, cx);
    assert_eq!(
        selected_id(page, cx),
        Some(added.id),
        "取消修改后选中的还是这一条"
    );

    // 真的改：金额、结束月份
    click(window, "tax-edit", cx);
    fill_all(
        window,
        page,
        &[
            (None, FIELD_AMOUNT, "1600.00"),
            (None, FIELD_END_MONTH, &month_text(month_after(9))),
        ],
        cx,
    );
    save_and_close(window, page, cx);
    let edited = records_of(&f.service, second.id);
    assert_eq!(edited.len(), 1, "修改不多出一条");
    assert_eq!(edited[0].id, added.id);
    assert_eq!(edited[0].amount_cents, 160_000);
    assert_eq!(edited[0].end_month, Some(period_of(month_after(9))));
    assert_eq!(edited[0].start_month, added.start_month, "起始没动");
    assert_eq!(edited[0].kind, HOUSING_RENT);
    assert!(
        deduction_audit(&f.service)
            .iter()
            .any(|entry| entry.action == codes::audit::MODIFY),
        "修改有日志"
    );
    let shown = state(page, cx, |page, _| page.shown().to_vec());
    assert_eq!(shown.len(), 2);
    assert_eq!(
        shown[added_row].record.amount_cents, 160_000,
        "列表里这一行跟着变"
    );
    assert_eq!(
        state(page, cx, |page, _| page.row_state(added_row)),
        Some(RecordState::Current)
    );

    // 按人筛选：只看第二个人时只剩他这一条；下拉停在他上；看没登记过的人是空状态
    let _unused = cx.update_window(window, |_, window, cx| {
        page.update(cx, |page, cx| {
            page.filter_person(Some(second.id), window, cx)
        });
    });
    settle(window, cx);
    assert_eq!(state(page, cx, |page, _| page.shown().len()), 1);
    assert_eq!(
        state(page, cx, |page, cx| page.person_pick_label(cx)),
        label_of(&f.service, second.id)
    );
    assert_eq!(
        selected_id(page, cx),
        Some(added.id),
        "选中的那一条还在表里"
    );
    let _unused = cx.update_window(window, |_, window, cx| {
        page.update(cx, |page, cx| {
            page.filter_person(Some(third.id), window, cx)
        });
    });
    settle(window, cx);
    assert!(state(page, cx, |page, _| page.shown().is_empty()));
    assert!(
        state(page, cx, |page, _| page.selected_row().is_none()),
        "被筛掉就不算选中"
    );
    check(window, cx, |window, _| {
        assert!(
            window.find("tax-empty").visible(),
            "这个人没有扣除记录时是空状态"
        );
    });
    // 回到全部人员
    let _unused = cx.update_window(window, |_, window, cx| {
        page.update(cx, |page, cx| page.filter_person(None, window, cx));
    });
    settle(window, cx);
    assert_eq!(state(page, cx, |page, _| page.shown().len()), 2);

    // 作废：选中那一条，两个按钮能点了
    click_row(window, added_row, cx);
    assert_eq!(selected_id(page, cx), Some(added.id));
    check(window, cx, |window, _| {
        assert_ne!(
            window.find("tax-void").disabled(),
            Some(true),
            "选中后能作废"
        );
        assert_ne!(
            window.find("tax-edit").disabled(),
            Some(true),
            "选中后能修改"
        );
        assert!(
            window.try_find("tax-void-confirm").is_none(),
            "确认框还没打开"
        );
    });
    // 原因空着就确认：就地提示，对话框不关
    click(window, "tax-void", cx);
    check(window, cx, |window, cx| {
        window.render_frame(cx);
        assert!(window.has_active_dialog(cx));
        let form = page.read(cx).void_form().expect("作废的确认框").clone();
        let impact = form.read(cx).impact();
        assert_eq!(impact.len(), 3, "影响范围三条：{impact:?}");
        assert_eq!(
            impact[0], "作废后这条扣除不再参与计算；已封账的税款所属期不变。",
            "第一条是要紧的那句"
        );
        assert!(
            impact[1].contains(&second.name)
                && impact[1].contains("住房租金")
                && impact[1].contains(&month_after(-2).display())
                && impact[1].contains(&month_after(9).display()),
            "第二条写明作废的是哪一条：{}",
            impact[1]
        );
        assert!(
            impact
                .iter()
                .any(|line| line == "这次作废（含原因）会记进操作日志。")
        );
        assert!(
            impact
                .iter()
                .all(|line| !line.contains("1600") && !line.contains("1,600")),
            "确认框里不写金额：{impact:?}"
        );
        window.click("tax-void-confirm", cx);
        window.render_frame(cx);
        assert!(window.has_active_dialog(cx), "原因空着不关");
        assert_problem_under(window, "reason-text-problem", "reason-text", "作废的原因");
    });
    assert!(!records_of(&f.service, second.id)[0].voided, "还没作废");

    // 填了原因再确认
    let reason = "测试：登记错了";
    let _unused = cx.update_window(window, |_, window, cx| {
        let form = page.read(cx).void_form().expect("作废的确认框").clone();
        form.update(cx, |form, cx| form.set_reason(reason, window, cx));
    });
    click(window, "tax-void-confirm", cx);
    settle(window, cx);
    check(window, cx, |window, cx| {
        window.render_frame(cx);
        assert!(!window.has_active_dialog(cx), "作废之后对话框关掉");
        assert!(page.read(cx).void_form().is_none());
    });
    // 服务层：那一条标了作废、没有删除；页面：留在列表里（已作废），不能再改
    let voided = records_of(&f.service, second.id);
    assert_eq!(voided.len(), 1, "作废不删除");
    assert!(voided[0].voided);
    assert_eq!(state(page, cx, |page, _| page.shown().len()), 2);
    let voided_row = state(page, cx, |page, _| page.row_of(added.id)).expect("还在表里");
    assert_eq!(
        state(page, cx, |page, _| page.row_state(voided_row)),
        Some(RecordState::Voided)
    );
    check(window, cx, |window, _| {
        for id in ["tax-void", "tax-edit"] {
            assert_eq!(
                window.find(id).disabled(),
                Some(true),
                "{id} 选中的是已作废的那一条时不能点"
            );
        }
    });
    let entry = deduction_audit(&f.service)
        .into_iter()
        .find(|entry| entry.action == codes::audit::VOID)
        .expect("作废的日志");
    assert!(
        entry.summary.contains(reason),
        "日志里有原因：{}",
        entry.summary
    );
    assert!(
        !entry.summary.contains("1600"),
        "日志不写金额：{}",
        entry.summary
    );
    assert!(
        records_of(&f.service, third.id).is_empty() && records_of(&f.service, first.id).len() == 1,
        "没动过的人一直没有记录"
    );
}

// ---------------------------------------------------------------------------
// 就地提示：时段重叠
// ---------------------------------------------------------------------------

/// 同一个人同一种扣除的时段重叠：界面查不出（要连同库里的各段一起看），是服务层拦下的——它把问题报在起始或结束
/// 月份上，说明带姓名、种类、两段日期段，红框就地画在那一栏下面，什么都不写；两头日期填对（正好插在空着的
/// 那一年里）就能保存。
#[gpui_kit::test]
fn overlapping_periods_are_reported_in_place(cx: &mut TestAppContext) {
    let f = open_tax_data(cx);
    let first = people(&f.service, 1)[0].id;
    let (window, page) = (f.window, &f.page);
    // 事先：前后两段，中间空着一年
    add_deduction(
        &f.service,
        first,
        CHILD_EDUCATION,
        "1000.00",
        month_after(-24),
        Some(month_after(-13)),
    );
    add_deduction(
        &f.service,
        first,
        CHILD_EDUCATION,
        "1000.00",
        month_after(-6),
        None,
    );
    touch_hub(&f.shell, cx);
    settle(window, cx);
    let before = records_of(&f.service, first);
    assert_eq!(before.len(), 2);

    // 新的一段从中间伸进前面那一段（自 20 个月前起、至 7 个月前止）：报在起始月份上
    open_add(window, cx);
    fill_all(
        window,
        page,
        &[
            (Some(first), FIELD_KIND, CHILD_EDUCATION),
            (None, FIELD_AMOUNT, "1000.00"),
            (None, FIELD_START_MONTH, &month_text(month_after(-20))),
            (None, FIELD_END_MONTH, &month_text(month_after(-7))),
        ],
        cx,
    );
    assert_eq!(problem_of(page, FIELD_START_MONTH, cx), None, "还没点保存");
    save_and_stay(window, cx);
    check(window, cx, |window, _| {
        assert_problem_under(window, "tax-from-problem", "tax-from", "起始月份");
        assert!(
            window.try_find("tax-to-problem").is_none(),
            "问题不挂在结束月份上"
        );
        assert!(
            window.try_find("tax-form-problem").is_none(),
            "不写在表单下面"
        );
    });
    let problem = problem_of(page, FIELD_START_MONTH, cx).expect("重叠的话写在起始月份下面");
    assert!(problem.contains("重叠"), "{problem}");
    assert!(
        problem.contains(&month_after(-24).display())
            && problem.contains(&month_after(-13).display()),
        "说明里写已有那一段的起止：{problem}"
    );
    assert!(
        problem.contains("先作废原来那一条") || problem.contains("改到空着的月份"),
        "说明里写怎么改：{problem}"
    );
    assert_eq!(problem_of(page, FIELD_END_MONTH, cx), None);
    assert_eq!(general_problem(page, cx), None);
    assert_eq!(records_of(&f.service, first), before, "重叠的一段没写进去");

    // 从前面伸进后面那一段（自 30 个月前起、至 3 个月前止）：要改的通常是这次的结束月份，报在结束月份上
    fill_all(
        window,
        page,
        &[
            (None, FIELD_START_MONTH, &month_text(month_after(-30))),
            (None, FIELD_END_MONTH, &month_text(month_after(-3))),
        ],
        cx,
    );
    assert_eq!(
        problem_of(page, FIELD_START_MONTH, cx),
        None,
        "内容一改，上一次的说明清掉"
    );
    save_and_stay(window, cx);
    check(window, cx, |window, _| {
        assert_problem_under(window, "tax-to-problem", "tax-to", "结束月份");
        assert!(window.try_find("tax-from-problem").is_none());
    });
    let problem = problem_of(page, FIELD_END_MONTH, cx).expect("报在结束月份上");
    assert!(problem.contains("重叠"), "{problem}");
    assert_eq!(records_of(&f.service, first), before, "还是什么都没写");

    // 两头的日期填对（正好插在空着的那一年里、止于后面那一段起之前的那个月）就能保存
    fill_all(
        window,
        page,
        &[
            (None, FIELD_START_MONTH, &month_text(month_after(-12))),
            (None, FIELD_END_MONTH, &month_text(month_after(-7))),
        ],
        cx,
    );
    assert_eq!(
        problem_of(page, FIELD_END_MONTH, cx),
        None,
        "内容一改，上一次的说明清掉"
    );
    save_and_close(window, page, cx);
    let saved = records_of(&f.service, first);
    assert_eq!(saved.len(), 3, "在中间插了一段");
    let inserted = saved
        .iter()
        .find(|record| record.start_month == period_of(month_after(-12)))
        .expect("插进去的那一段");
    assert_eq!(inserted.end_month, Some(period_of(month_after(-7))));
    assert_eq!(state(page, cx, |page, _| page.shown().len()), 3);
    assert!(
        deduction_audit(&f.service)
            .iter()
            .filter(|entry| entry.action == codes::audit::REGISTER)
            .count()
            == 3,
        "事先两段加插进去的一段"
    );
}

// ---------------------------------------------------------------------------
// 提醒：超过参考标准、日期段落在已封账的税款所属期
// ---------------------------------------------------------------------------

/// 每月金额超过参考标准：照常保存（不拦），保存后横幅里显示服务层那句提醒（橙色）、能关；等于参考标准不提醒。
#[gpui_kit::test]
fn an_amount_above_the_reference_shows_a_reminder_after_saving(cx: &mut TestAppContext) {
    let f = open_tax_data(cx);
    let first = people(&f.service, 1)[0].id;
    let (window, page) = (f.window, &f.page);
    fill_rules(&f.service);
    settle(window, cx);
    assert!(state(page, cx, |page, _| page.hints().is_empty()));

    open_add(window, cx);
    fill_all(
        window,
        page,
        &[
            (Some(first), FIELD_KIND, HOUSING_RENT),
            (None, FIELD_AMOUNT, "2000.00"),
            (None, FIELD_START_MONTH, &month_text(month_after(-1))),
        ],
        cx,
    );
    assert!(
        state(page, cx, |page, _| page.hints().is_empty()),
        "填的时候界面不比参考标准，保存前没有提醒"
    );
    save_and_close(window, page, cx);
    assert_eq!(
        state(page, cx, |page, _| page.hints().to_vec()),
        vec![
            "「住房租金」的现行参考标准是每月 1,500.00 元，你填的是 2,000.00 元，请核对"
                .to_string()
        ],
        "超过参考标准的提醒写进横幅（只提示、不拦）"
    );
    assert_eq!(
        records_of(&f.service, first)[0].amount_cents,
        200_000,
        "照常保存"
    );
    check(window, cx, |window, cx| {
        window.render_frame(cx);
        assert!(
            window.find("tax-banner-traceback").visible(),
            "提醒的横幅画出来"
        );
        // 横幅上的字和页面底部操作行都在窗口里：横幅不能把表格、按钮挤出窗口
        let footer = window.find("tax-footer").bounds();
        assert!(
            f32::from(footer.bottom()) <= WINDOW_HEIGHT,
            "底部操作行伸出了窗口：{footer:?}"
        );
    });
    // 横幅能关；关了不再画，页面上的别的还在
    let _unused = cx.update_window(window, |_, window, cx| {
        window.within("tax-banner-traceback").click("close", cx);
    });
    settle(window, cx);
    assert!(state(page, cx, |page, _| page.hints().is_empty()));
    check(window, cx, |window, _| {
        assert!(
            window.try_find("tax-banner-traceback").is_none(),
            "关掉之后横幅不画"
        );
        assert!(window.find("tax-add").visible());
    });

    // 等于参考标准（子女教育 2,000.00）不提醒
    open_add(window, cx);
    fill_all(
        window,
        page,
        &[
            (Some(first), FIELD_KIND, CHILD_EDUCATION),
            (None, FIELD_AMOUNT, "2000.00"),
            (None, FIELD_START_MONTH, &month_text(month_after(-1))),
        ],
        cx,
    );
    save_and_close(window, page, cx);
    assert!(
        state(page, cx, |page, _| page.hints().is_empty()),
        "等于参考标准不提醒"
    );
    check(window, cx, |window, _| {
        assert!(window.try_find("tax-banner-traceback").is_none());
    });
}

/// 日期段落在已封账的税款所属期里：表单不拦，保存成功；横幅里是服务层那句"已封账月份的工资不变，……按累计数补扣回来"；
/// 已封账月份里存下来的金额不变。
#[gpui_kit::test]
fn a_deduction_in_closed_tax_periods_shows_the_hint_without_blocking(cx: &mut TestAppContext) {
    let f = open_tax_data(cx);
    let (window, page) = (f.window, &f.page);
    let (month, employee) = close_this_month(&f.service);
    let stored_before = stored_amounts(&f.service, month, employee);
    touch_hub(&f.shell, cx);
    settle(window, cx);
    assert!(state(page, cx, |page, _| page.hints().is_empty()));

    // 起始月就是已封账的那个税款所属期
    open_add(window, cx);
    fill_all(
        window,
        page,
        &[
            (Some(employee), FIELD_KIND, CHILD_EDUCATION),
            (None, FIELD_AMOUNT, "2000.00"),
            (None, FIELD_START_MONTH, &month_text(month.0)),
        ],
        cx,
    );
    save_and_close(window, page, cx);
    assert_eq!(
        state(page, cx, |page, _| page.hints().to_vec()),
        vec![TRACEBACK_HINT.to_string()],
        "服务层的追溯提示写进横幅（只提示、不拦）"
    );
    check(window, cx, |window, cx| {
        window.render_frame(cx);
        assert!(
            window.find("tax-banner-traceback").visible(),
            "追溯提示的横幅画出来"
        );
    });
    assert_eq!(
        stored_amounts(&f.service, month, employee),
        stored_before,
        "已封账月份存的金额不变"
    );
    let saved = records_of(&f.service, employee);
    assert_eq!(saved.len(), 1, "照常保存");
    assert_eq!(saved[0].start_month, period_of(month.0));
}

/// 某个月工资表里某个人的全部存下来的格（项目编码 → 金额）。
fn stored_amounts(
    service: &HrService,
    month: PayMonth,
    employee: EmployeeId,
) -> std::collections::BTreeMap<String, Option<i64>> {
    service
        .payroll(month)
        .expect("工资表")
        .lines
        .into_iter()
        .find(|line| line.employee_id == employee)
        .expect("这个月名单里有他")
        .amounts
}

// ---------------------------------------------------------------------------
// 导入：只走预览这一条路
// ---------------------------------------------------------------------------

/// 导入文件里的一行（工号、姓名、扣除项目、每月金额（元）、起始、结束、备注）；结束空着是一直有效。
fn import_row(no: &str, name: &str, kind: &str, amount: &str, start: YearMonth) -> Vec<String> {
    vec![
        no.to_string(),
        name.to_string(),
        kind.to_string(),
        amount.to_string(),
        month_text(start),
        String::new(),
        "测试：编造的导入".to_string(),
    ]
}

/// 经页面打开导入的预览（不弹选择框；选到文件之后页面走的也是这里），等后台核对完。
fn open_preview(
    f: &Fixture,
    file: PathBuf,
    cx: &mut TestAppContext,
) -> gpui_kit::Entity<ImportPreview> {
    let page = f.page.clone();
    let mut preview = None;
    let _unused = cx.update_window(f.window, |_, window, cx| {
        page.update(cx, |page, cx| page.open_import_file(file, window, cx));
        let found = page.read(cx).import_preview().expect("预览开着").clone();
        assert!(found.read(cx).busy(), "读文件、核对期间是忙的");
        preview = Some(found);
    });
    let preview = preview.expect("预览开着");
    settle(f.window, cx);
    preview
}

/// 导入只走预览：选了文件先核对，汇总行和问题表摆在对话框里；有问题的行存在时"确认导入"是灰的、取消什么都不写；
/// 换成没有问题的文件，确认之后记录写进去、列表更新、对话框关掉，日志里有一条导入（不写金额）；全部和已有的一样
/// （全跳过）时没有已封账月份的提醒。
#[gpui_kit::test]
fn the_import_goes_through_a_preview_before_writing(cx: &mut TestAppContext) {
    let f = open_tax_data(cx);
    let who = people(&f.service, 3);
    let (window, page) = (f.window, &f.page);
    settle(window, cx);
    let good = vec![
        import_row(
            &who[0].employee_no,
            &who[0].name,
            "子女教育",
            "2000.00",
            month_after(-2),
        ),
        import_row(
            &who[1].employee_no,
            &who[1].name,
            "住房租金",
            "1500.00",
            month_after(-1),
        ),
    ];

    // 文件里两行好的、六行工号找不到的：对话框先开在"正在读取"上，读完摆出预览
    let mut rows = good.clone();
    rows.extend((0..6).map(|ix| {
        import_row(
            &format!("{MISSING_NO}{ix:02}"),
            "测试乙",
            "子女教育",
            "1000.00",
            month_after(-1),
        )
    }));
    let preview = open_preview(&f, deduction_workbook("有问题.xlsx", &rows), cx);
    assert_eq!(
        read(&preview, cx, |preview, _| preview.file_name()),
        "有问题.xlsx"
    );
    assert!(!read(&preview, cx, |preview, _| preview.busy()));
    let view = read(&preview, cx, |preview, _| preview.preview().cloned()).expect("核对的结果");
    assert_eq!(
        (view.rows, view.to_insert, view.to_update, view.to_skip),
        (8, 2, 0, 0)
    );
    assert_eq!(view.problems.len(), 6);
    assert!(view.has_errors);
    assert_eq!(
        read(&preview, cx, |preview, _| preview.summary_text()),
        "文件 有问题.xlsx · 工作表「扣除记录」：新增 2 条 · 修改 0 条 · 跳过 0 条（和已有的一样） · 有问题 6 条"
    );
    assert!(!read(&preview, cx, |preview, _| preview.can_confirm()));
    check(window, cx, |window, _| {
        let summary = window.find("tax-import-summary");
        assert!(summary.visible(), "{summary:?}");
        assert!(
            window.find("tax-import-error-note").visible(),
            "有问题时那一句红字"
        );
        assert!(window.find("tax-import-backup-note").visible());
        assert!(
            window.find("tax-import-closed-note").visible(),
            "有东西要写时提醒已封账月份的事"
        );
        assert_eq!(
            window.find("tax-import-confirm").disabled(),
            Some(true),
            "有问题的行存在时不能确认导入"
        );
        assert!(window.try_find("tax-import-clean").is_none());
        // 对话框整个在窗口里；内容区保持着定下来的高度；问题表有真正的高度、第 0 行画出来了
        let surface = window.find("surface").bounds();
        assert!(f32::from(surface.top()) >= 0. && f32::from(surface.bottom()) <= WINDOW_HEIGHT);
        assert!(f32::from(surface.left()) >= 0. && f32::from(surface.right()) <= WINDOW_WIDTH);
        let body = window.find("tax-import-body").bounds();
        assert!(
            (f32::from(body.size.height) - DIALOG_BODY_HEIGHT).abs() < 0.5,
            "内容区的高度应是窗口高度减 180px：{body:?}"
        );
        let scoped = window.within("tax-import-body");
        let tables = scoped.find_all("table");
        assert_eq!(tables.len(), 1, "对话框里只有问题表");
        let height = f32::from(tables[0].bounds().size.height);
        assert!(
            height >= MIN_DIALOG_TABLE,
            "画出来的问题表只有 {height}px 高，问题行没有地方画"
        );
        assert!(scoped.find("tax-import-table").visible());
        assert!(scoped.find("tax-import-problems").visible());
        for row in 0..4usize {
            let found = scoped.find(ElementId::from(("row", row)));
            assert!(found.visible(), "问题表第 {row} 行没有画出来：{found:?}");
        }
        for id in [
            "tax-import-cancel",
            "tax-import-repick",
            "tax-import-confirm",
        ] {
            let button = window.find(id);
            assert!(button.visible(), "{id} 要画出来：{button:?}");
            assert!(
                f32::from(button.bounds().bottom()) <= WINDOW_HEIGHT,
                "{id} 伸出了窗口：{:?}",
                button.bounds()
            );
        }
    });
    assert_eq!(
        read(&preview, cx, |preview, _| preview.closed_month_note()),
        Some(IMPORT_CLOSED_MONTH_NOTE)
    );

    // 取消：什么都不写
    click(window, "tax-import-cancel", cx);
    settle(window, cx);
    check(window, cx, |window, cx| {
        assert!(!window.has_active_dialog(cx), "取消之后对话框关掉");
    });
    assert!(
        f.service.tax_deductions(None).expect("清单").is_empty(),
        "取消不写"
    );
    assert!(state(page, cx, |page, _| page.shown().is_empty()));

    // 换成没有问题的文件：确认键能点了
    let clean = deduction_workbook("没有问题.xlsx", &good);
    let preview = open_preview(&f, clean.clone(), cx);
    let view = read(&preview, cx, |preview, _| preview.preview().cloned()).expect("核对的结果");
    assert_eq!(
        (view.to_insert, view.problems.len(), view.has_errors),
        (2, 0, false)
    );
    assert!(read(&preview, cx, |preview, _| preview.can_confirm()));
    check(window, cx, |window, _| {
        assert!(
            window.find("tax-import-clean").visible(),
            "一行问题都没有时写一句说明"
        );
        assert!(
            window.try_find("tax-import-table").is_none(),
            "没有表格可量"
        );
        // 没有问题表时内容区按自然高度，不再撑到定下来的高度（撑满了对话框下面是一大块空白）
        let body = window.find("tax-import-body").bounds();
        assert!(
            f32::from(body.size.height) < DIALOG_BODY_HEIGHT / 2.,
            "没有问题表时内容区不该再是定下来的高度：{body:?}"
        );
        assert_ne!(
            window.find("tax-import-confirm").disabled(),
            Some(true),
            "能确认导入"
        );
    });

    // 确认导入：先自动备份再写（服务层），对话框关掉，列表跟着更新，日志里有一条导入
    click(window, "tax-import-confirm", cx);
    settle(window, cx);
    check(window, cx, |window, cx| {
        assert!(!window.has_active_dialog(cx), "导入之后对话框关掉");
    });
    let result = read(&preview, cx, |preview, _| preview.result().cloned()).expect("导入的结果");
    assert_eq!((result.inserted, result.updated, result.skipped), (2, 0, 0));
    assert!(
        result.backup.is_file(),
        "导入之前自动做的备份：{}",
        result.backup.display()
    );
    let saved = f.service.tax_deductions(None).expect("清单");
    assert_eq!(saved.len(), 2);
    assert_eq!(
        state(page, cx, |page, _| page.shown().len()),
        2,
        "页面重新取数"
    );
    let entry = deduction_audit(&f.service)
        .into_iter()
        .find(|entry| entry.action == codes::audit::IMPORT)
        .expect("导入的日志");
    // 日志末尾是备份文件的路径，文件名带着做备份的时刻（before-import-20261225-200001）、目录里带着进程号，
    // 在整句里找数字会撞上它们（2026-12-25 20:00 跑的时候"20:00"就被当成了 2000）。只看路径前面的那一段
    let summary = entry
        .summary
        .split("导入前的数据备份在")
        .next()
        .unwrap_or_default();
    assert!(summary.contains("新增 2 条"), "{summary}");
    assert!(
        !summary.contains("2000") && !summary.contains("1500"),
        "日志不写金额：{summary}"
    );

    // 再导一遍同样的文件：全部跳过（和已有的一样），这时没有已封账月份的提醒
    let preview = open_preview(&f, clean, cx);
    let view = read(&preview, cx, |preview, _| preview.preview().cloned()).expect("核对的结果");
    assert_eq!((view.to_insert, view.to_skip), (0, 2));
    assert_eq!(
        read(&preview, cx, |preview, _| preview.closed_month_note()),
        None
    );
    check(window, cx, |window, _| {
        assert!(window.try_find("tax-import-closed-note").is_none());
    });
    let _unused = cx.update_window(window, |_, window, cx| {
        window.click("tax-import-cancel", cx);
    });
    settle(window, cx);
}

// ---------------------------------------------------------------------------
// 期初累计数小向导
// ---------------------------------------------------------------------------

/// 点页面上的"期初累计数…"打开向导，返回它的实体。
fn open_wizard(f: &Fixture, cx: &mut TestAppContext) -> gpui_kit::Entity<OpeningWizard> {
    click(f.window, "tax-opening", cx);
    let wizard = wizard_of(&f.page, cx);
    settle(f.window, cx);
    check(f.window, cx, |window, cx| {
        assert!(window.has_active_dialog(cx), "向导在对话框里");
    });
    wizard
}

/// 在向导上点一个按钮，等后台的事跑完。
fn wizard_click(window: AnyWindowHandle, id: &'static str, cx: &mut TestAppContext) {
    click(window, id, cx);
    settle(window, cx);
}

/// 第一步填的是默认值（今年、上一期）：点"下一步"进到核对那一步，等默认值取回来。
fn to_verify(window: AnyWindowHandle, cx: &mut TestAppContext) {
    wizard_click(window, "opening-next", cx);
}

/// 在右边表单里填一栏。
fn fill_row(
    window: AnyWindowHandle,
    wizard: &gpui_kit::Entity<OpeningWizard>,
    field: &'static str,
    value: &str,
    cx: &mut TestAppContext,
) {
    let wizard = wizard.clone();
    let _unused = cx.update_window(window, |_, window, cx| {
        wizard.update(cx, |wizard, cx| wizard.fill_row(field, value, window, cx))
    });
    settle(window, cx);
}

/// 给选中的那个人录一行：五个框照 `row` 填（空串不动），点"保存并录下一人"。
fn enter_row(
    window: AnyWindowHandle,
    wizard: &gpui_kit::Entity<OpeningWizard>,
    row: (&str, &str, &str, &str, &str),
    cx: &mut TestAppContext,
) {
    for (field, value) in [
        (FIELD_INCOME, row.0),
        (FIELD_SPECIAL, row.1),
        (FIELD_EXTRA, row.2),
        (FIELD_TAX, row.3),
        (FIELD_MONTHS, row.4),
    ] {
        if !value.is_empty() {
            fill_row(window, wizard, field, value, cx);
        }
    }
    wizard_click(window, "opening-save-row", cx);
}

/// 往向导第一步的某一栏填（纳税年度、截至期）。程序填值不发事件，`fill_pick` 替界面清掉上一次的提示。
fn fill_pick(
    window: AnyWindowHandle,
    wizard: &gpui_kit::Entity<OpeningWizard>,
    field: &'static str,
    value: &str,
    cx: &mut TestAppContext,
) {
    let wizard = wizard.clone();
    let _unused = cx.update_window(window, |_, window, cx| {
        wizard.update(cx, |wizard, cx| wizard.fill_pick(field, value, window, cx))
    });
    settle(window, cx);
}

/// 选中向导人员表里第 `ix` 行（换人；换过去的那个人的字摆到右边表单里）。
fn pick_row(
    window: AnyWindowHandle,
    wizard: &gpui_kit::Entity<OpeningWizard>,
    ix: usize,
    cx: &mut TestAppContext,
) {
    let wizard = wizard.clone();
    let _unused = cx.update_window(window, |_, window, cx| {
        wizard.update(cx, |wizard, cx| wizard.pick_row(ix, window, cx))
    });
    settle(window, cx);
}

/// 一个一定不超过截至月份的任职受雇月份数（领域层拒绝"月份数超过截至月份"）：取截至期那个月。
/// 默认截至期跟着系统日期走（今天是 1 月时是当年的 1 月），所以用例里不写死"2""3"这样的数。
fn months_at_cut_off(as_of: TaxPeriod) -> String {
    i32::from(as_of.0.month).to_string()
}

/// 库里某个人这一年的期初累计数；没有时是 `None`。
fn stored_of(service: &HrService, year: i16, employee: EmployeeId) -> Option<TaxOpening> {
    service
        .tax_openings(year)
        .expect("期初累计数")
        .into_iter()
        .find(|opening| opening.employee_id == employee)
}

/// 向导第一步、核对那一步的画面：年度和截至期按今天预填（同一年）；填错进不了第二步；进了核对那一步，每个没作废的
/// 员工一条、任职受雇月份数是服务层估的默认值；逐人录完保存，人人有数、没有提醒时对话框直接关；再打开向导时都已录过。
#[gpui_kit::test]
fn the_opening_wizard_fills_everyone(cx: &mut TestAppContext) {
    let f = open_tax_data(cx);
    let (window, page) = (f.window, &f.page);
    // 空库里没有人：登记三个，向导给每个没作废的员工一条
    let who = people(&f.service, 3);
    let year = hr_ui::pages::pay::tax_data::default_year();
    let as_of = hr_ui::pages::pay::tax_data::default_as_of();
    assert_eq!(as_of.tax_year(), year, "默认的截至期和纳税年度同一年");
    let wizard = open_wizard(&f, cx);
    assert_eq!(read(&wizard, cx, |wizard, _| wizard.step()), Step::Pick);
    assert_eq!(
        read(&wizard, cx, |wizard, cx| wizard.year_text(cx)),
        year.to_string()
    );
    assert_eq!(
        read(&wizard, cx, |wizard, cx| wizard.as_of_text(cx)),
        as_of.display()
    );
    check(window, cx, |window, _| {
        for id in [
            "tax-opening-wizard",
            "opening-pick-step",
            "opening-pick-note",
            "opening-year",
            "opening-as-of",
            "opening-cancel",
            "opening-next",
        ] {
            assert!(window.find(id).visible(), "{id} 要画出来");
        }
        let body = window.find("tax-opening-body").bounds();
        assert!(
            (f32::from(body.size.height) - DIALOG_BODY_HEIGHT).abs() < 0.5,
            "内容区的高度应是窗口高度减 180px：{body:?}"
        );
        assert_ne!(window.find("opening-next").disabled(), Some(true));
    });

    // 填错进不了第二步：年份不是四位数
    let _unused = cx.update_window(window, |_, window, cx| {
        wizard.update(cx, |wizard, cx| {
            wizard.fill_pick(FIELD_YEAR, "abc", window, cx)
        })
    });
    wizard_click(window, "opening-next", cx);
    assert_eq!(
        read(&wizard, cx, |wizard, _| wizard.step()),
        Step::Pick,
        "填错留在第一步"
    );
    let problem =
        read(&wizard, cx, |wizard, _| wizard.pick_problem(FIELD_YEAR)).expect("年份的问题");
    assert!(problem.contains("纳税年度要写成"), "{problem}");
    check(window, cx, |window, _| {
        assert_problem_under(window, "opening-year-problem", "opening-year", "纳税年度");
        assert!(window.try_find("opening-as-of-problem").is_none());
    });
    // 截至期不在纳税年度里
    let next_year = format!("{}-11", i32::from(year) + 1);
    let _unused = cx.update_window(window, |_, window, cx| {
        wizard.update(cx, |wizard, cx| {
            wizard.fill_pick(FIELD_YEAR, &year.to_string(), window, cx);
            wizard.fill_pick(FIELD_AS_OF, &next_year, window, cx)
        })
    });
    wizard_click(window, "opening-next", cx);
    assert_eq!(read(&wizard, cx, |wizard, _| wizard.step()), Step::Pick);
    assert_eq!(
        read(&wizard, cx, |wizard, _| wizard.pick_problem(FIELD_YEAR)),
        None,
        "年份改对了，那一栏不再报"
    );
    assert_eq!(
        read(&wizard, cx, |wizard, _| wizard.pick_problem(FIELD_AS_OF)).as_deref(),
        Some("截至的税款所属期要和纳税年度同一年")
    );
    check(window, cx, |window, _| {
        assert_problem_under(window, "opening-as-of-problem", "opening-as-of", "截至期");
    });

    // 填对：进到核对那一步，默认值来自服务层
    let _unused = cx.update_window(window, |_, window, cx| {
        wizard.update(cx, |wizard, cx| {
            wizard.fill_pick(FIELD_AS_OF, &as_of.display(), window, cx)
        })
    });
    wizard_click(window, "opening-next", cx);
    assert_eq!(read(&wizard, cx, |wizard, _| wizard.step()), Step::Verify);
    assert!(!read(&wizard, cx, |wizard, _| wizard.busy()));
    assert!(
        read(&wizard, cx, |wizard, _| wizard
            .problem()
            .map(str::to_string))
        .is_none()
    );
    let drafts = read(&wizard, cx, |wizard, _| wizard.drafts().to_vec());
    let expected = f
        .service
        .tax_opening_drafts(year, as_of)
        .expect("服务层的默认值");
    assert_eq!(drafts.len(), who.len(), "每个没作废的员工一条");
    assert_eq!(drafts, expected, "默认值原样来自 tax_opening_drafts");
    assert!(drafts.iter().all(|draft| !draft.recorded), "这一年还没录过");
    let count = drafts.len();
    // 停在第一个还没录的人上：右边表单只有月份数的默认值，四个金额空着
    assert_eq!(
        read(&wizard, cx, |wizard, _| wizard.selected_index()),
        Some(0)
    );
    assert_eq!(
        read(&wizard, cx, |wizard, cx| wizard.row_texts(cx)),
        hr_ui::pages::pay::tax_data::OpeningTexts {
            months: drafts[0].months_employed_default.to_string(),
            ..Default::default()
        }
    );
    check(window, cx, |window, _| {
        // 左边人员表有真正的高度、第 0 行画出来了；右边的表单和按钮都在窗口里够得着
        let scoped = window.within("tax-opening-body");
        let tables = scoped.find_all("table");
        assert_eq!(tables.len(), 1, "向导里只有人员表");
        let height = f32::from(tables[0].bounds().size.height);
        assert!(
            height >= MIN_DIALOG_TABLE,
            "画出来的人员表只有 {height}px 高，数据行没有地方画"
        );
        assert!(scoped.find("opening-table").visible());
        assert!(scoped.find("opening-people").visible());
        for row in 0..3usize {
            let found = scoped.find(ElementId::from(("row", row)));
            assert!(found.visible(), "人员表第 {row} 行没有画出来：{found:?}");
        }
        for id in [
            "opening-row-person",
            "opening-row-form",
            "opening-income",
            "opening-special",
            "opening-extra",
            "opening-tax",
            "opening-months",
            "opening-save-row",
            "opening-prev",
            "opening-next",
        ] {
            let found = window.find(id);
            assert!(found.visible(), "{id} 要画出来：{found:?}");
            assert!(
                f32::from(found.bounds().bottom()) <= WINDOW_HEIGHT,
                "{id} 伸出了窗口：{:?}",
                found.bounds()
            );
        }
    });

    // 逐人录：每人一点累计收入（月份数是 0 的人收入也填 0），月份数照默认值；点"保存并录下一人"跳到下一个还没录的人
    for (ix, draft) in drafts.iter().enumerate() {
        assert_eq!(
            read(&wizard, cx, |wizard, _| wizard.selected_index()),
            Some(ix),
            "录到第 {ix} 个人"
        );
        let months = draft.months_employed_default;
        let income = if months == 0 { "0.00" } else { "10000.00" };
        enter_row(
            window,
            &wizard,
            (income, "", "", "", &months.to_string()),
            cx,
        );
        assert_eq!(
            read(&wizard, cx, |wizard, _| wizard.entered_count()),
            ix + 1
        );
    }
    assert_eq!(
        read(&wizard, cx, |wizard, _| wizard.entered_count()),
        count,
        "人人有数"
    );

    // 下一步：写明将保存哪一年、截至哪一期、共几人
    wizard_click(window, "opening-next", cx);
    assert_eq!(read(&wizard, cx, |wizard, _| wizard.step()), Step::Save);
    assert_eq!(
        read(&wizard, cx, |wizard, _| wizard.confirm_text()),
        format!(
            "将保存 {year} 年截至 {} 的期初累计数：共 {count} 人，清单里没有的人不动。",
            as_of.display()
        )
    );
    check(window, cx, |window, _| {
        let text = window.find("opening-confirm-text");
        assert!(text.visible(), "{text:?}");
        assert!(
            text.label()
                .unwrap_or_default()
                .contains(&format!("共 {count} 人"))
        );
        assert!(window.find("opening-confirm").visible());
        assert_ne!(window.find("opening-confirm").disabled(), Some(true));
        assert!(
            window.try_find("opening-fix").is_none(),
            "还没保存，没有提醒"
        );
    });

    // 保存：全部写进去，没有提醒，对话框直接关
    wizard_click(window, "opening-confirm", cx);
    check(window, cx, |window, cx| {
        assert!(
            !window.has_active_dialog(cx),
            "没有提醒时保存之后对话框关掉"
        );
    });
    let report = read(&wizard, cx, |wizard, _| wizard.report().cloned()).expect("保存的结果");
    assert_eq!(report.written, count);
    assert!(report.warnings.is_empty());
    let stored = f.service.tax_openings(year).expect("期初累计数");
    assert_eq!(stored.len(), count, "人人有数");
    assert!(
        stored.iter().all(|opening| opening.tax_year == year
            && opening.as_of_month == as_of
            && opening.source == "typed"),
        "年度、截至期以第一步填的为准，来源是录入"
    );
    for opening in &stored {
        let draft = drafts
            .iter()
            .find(|draft| draft.employee == opening.employee_id)
            .expect("清单里的人");
        let income = if draft.months_employed_default == 0 {
            0
        } else {
            1_000_000
        };
        assert_eq!(
            (
                opening.cumulative_income_cents,
                opening.cumulative_special_deduction_cents,
                opening.cumulative_extra_deduction_cents,
                opening.cumulative_tax_cents,
                opening.months_employed
            ),
            (income, 0, 0, 0, draft.months_employed_default),
            "录进去的就是表单里填的；空着的金额是 0"
        );
    }
    let log = opening_audit(&f.service);
    assert_eq!(log.len(), 1);
    assert_eq!(log[0].action, codes::audit::MODIFY);
    assert_eq!(
        log[0].summary,
        format!("保存 {year} 年度个税期初累计数：{count} 人（录入）")
    );

    // 再打开向导：默认值还在（都已录过），录过的人带出库里那五个数
    let wizard = open_wizard(&f, cx);
    to_verify(window, cx);
    let drafts = read(&wizard, cx, |wizard, _| wizard.drafts().to_vec());
    assert!(drafts.iter().all(|draft| draft.recorded), "都已经录过");
    assert_eq!(
        read(&wizard, cx, |wizard, cx| wizard.row_texts(cx).income),
        if drafts[0].months_employed_default == 0 {
            "0.00"
        } else {
            "10000.00"
        },
        "录过的人带出库里的数"
    );
    assert!(
        state(page, cx, |page, _| page.hints().is_empty()),
        "期初累计数不往横幅里写"
    );
}

/// 保存后有提醒：对话框不关、停在这一步逐条列，每条带着姓名；工资规则里一个税参数都没有时提醒是按参考值算的，
/// 那句"按参考的个税参数算的"跟着显示、版面放得下；"回去改"回到核对那一步并选中第一条提醒里的那个人；改对了再保存
/// 没有提醒，对话框关。
#[gpui_kit::test]
fn opening_warnings_are_shown_with_names_after_saving(cx: &mut TestAppContext) {
    let f = open_tax_data(cx);
    // 空库里没有人：登记三个，向导的核对步骤才有行；第三个不录，确认框里"还有 N 人没录"才出现
    let who = people(&f.service, 3);
    let (window, page) = (f.window, &f.page);
    let year = hr_ui::pages::pay::tax_data::default_year();
    let wizard = open_wizard(&f, cx);
    to_verify(window, cx);
    // 向导里的人按工号排：头两个就是清单里的第一、第二个
    let drafts = read(&wizard, cx, |wizard, _| wizard.drafts().to_vec());
    let first = drafts[0].clone();

    // 第一个人：累计已预扣税额比按累计收入算出来的还多
    enter_row(window, &wizard, ("10000.00", "", "", "600.00", "1"), cx);
    // 第二个人：正常（月份数跟着截至期走，不写死：今天是 1 月时默认截至期是 1 月，填 2 会被领域层拒绝）
    enter_row(
        window,
        &wizard,
        (
            "10000.00",
            "",
            "",
            "",
            &months_at_cut_off(hr_ui::pages::pay::tax_data::default_as_of()),
        ),
        cx,
    );
    assert_eq!(read(&wizard, cx, |wizard, _| wizard.entered_count()), 2);
    wizard_click(window, "opening-next", cx);
    assert_eq!(read(&wizard, cx, |wizard, _| wizard.step()), Step::Save);
    wizard_click(window, "opening-confirm", cx);

    // 有提醒：对话框不关，停在这一步
    assert_eq!(read(&wizard, cx, |wizard, _| wizard.step()), Step::Save);
    assert!(read(&wizard, cx, |wizard, _| wizard.showing_warnings()));
    let report = read(&wizard, cx, |wizard, _| wizard.report().cloned()).expect("保存的结果");
    assert_eq!(report.written, 2, "提醒不拦，照常保存");
    assert_eq!(report.warnings.len(), 1);
    let warning = &report.warnings[0];
    assert_eq!(warning.employee, first.employee);
    assert!(
        warning.message.contains(&first.name),
        "带着姓名：{}",
        warning.message
    );
    assert!(warning.message.contains("还多"), "{}", warning.message);
    assert!(
        warning.message.contains(REFERENCE_PARAMS_NOTE),
        "按参考值算的那一条后面注明：{}",
        warning.message
    );
    assert_eq!(f.service.tax_openings(year).expect("期初累计数").len(), 2);
    check(window, cx, |window, cx| {
        assert!(window.has_active_dialog(cx), "有提醒时对话框不关");
        // 提醒逐条带姓名地画出来，整行在对话框里放得下（句子长，自己折行）
        let line = window.find("opening-warning-0");
        assert!(line.visible(), "{line:?}");
        let body = window.find("tax-opening-body").bounds();
        let line = line.bounds();
        assert!(
            f32::from(line.right()) <= f32::from(body.right()) + 0.5
                && f32::from(line.bottom()) <= WINDOW_HEIGHT,
            "提醒伸出了对话框：{line:?} / {body:?}"
        );
        assert!(window.find("opening-warning-title").visible());
        // "回去改""完成"都在、能点；"保存"不再画（已经保存过了）
        for id in ["opening-fix", "opening-done"] {
            let button = window.find(id);
            assert!(button.visible(), "{id} 要画出来：{button:?}");
            assert_ne!(button.disabled(), Some(true), "{id} 要能点");
            assert!(
                f32::from(button.bounds().bottom()) <= WINDOW_HEIGHT,
                "{id} 伸出了窗口：{:?}",
                button.bounds()
            );
        }
        assert!(window.try_find("opening-confirm").is_none());
        assert!(window.try_find("opening-next").is_none());
        assert_eq!(wizard.read(cx).row_problems().len(), 0);
    });

    // 回去改：回到核对那一步，选中第一条提醒里的那个人，表单里是他录的数
    wizard_click(window, "opening-fix", cx);
    assert_eq!(read(&wizard, cx, |wizard, _| wizard.step()), Step::Verify);
    let selected = read(&wizard, cx, |wizard, _| wizard.selected_index()).expect("选中一个人");
    assert_eq!(
        read(&wizard, cx, |wizard, _| wizard.drafts()[selected].employee),
        first.employee,
        "选中第一条提醒里的那个人"
    );
    assert_eq!(
        read(&wizard, cx, |wizard, cx| wizard.row_texts(cx).tax),
        "600.00"
    );
    check(window, cx, |window, _| {
        let scoped = window.within("tax-opening-body");
        assert_eq!(
            scoped.find_all("table").len(),
            1,
            "回到核对那一步，人员表还在"
        );
        assert_eq!(
            scoped.find(ElementId::from(("row", selected))).selected(),
            Some(true),
            "人员表里选中的是他"
        );
        assert!(window.find("opening-save-row").visible() && window.find("opening-next").visible());
    });

    // 改对了再保存：没有提醒，对话框关
    fill_row(window, &wizard, FIELD_TAX, "0.00", cx);
    wizard_click(window, "opening-save-row", cx);
    assert_eq!(
        read(&wizard, cx, |wizard, _| wizard.entered_count()),
        2,
        "改了不会多出人"
    );
    wizard_click(window, "opening-next", cx);
    assert_eq!(
        read(&wizard, cx, |wizard, _| wizard.confirm_text()),
        format!(
            "将保存 {year} 年截至 {} 的期初累计数：共 2 人；还有 {} 人没录，清单里没有的人不动。",
            hr_ui::pages::pay::tax_data::default_as_of().display(),
            who.len() - 2
        )
    );
    wizard_click(window, "opening-confirm", cx);
    check(window, cx, |window, cx| {
        assert!(
            !window.has_active_dialog(cx),
            "没有提醒时保存之后对话框关掉"
        );
    });
    assert_eq!(
        read(&wizard, cx, |wizard, _| wizard.warnings().len()),
        0,
        "改对了就没有提醒"
    );
    let stored = f
        .service
        .tax_openings(year)
        .expect("期初累计数")
        .into_iter()
        .find(|opening| opening.employee_id == first.employee)
        .expect("还是那一条");
    assert_eq!(stored.cumulative_tax_cents, 0);
    assert_eq!(opening_audit(&f.service).len(), 2, "保存了两次");
    assert!(state(page, cx, |page, _| page.hints().is_empty()));
}

/// 有一行不合法（累计金额是负数、任职受雇月份数超过截至月份当年过的月份数）：整批不写，回到核对那一步；
/// 按 `Issues` 的 `field`（工号）选中那个人，原因逐条画在右边表单下面，涉及的输入框描红；改好再保存时下一个人轮到。
#[gpui_kit::test]
fn a_rejected_opening_row_selects_that_person_by_employee_number(cx: &mut TestAppContext) {
    let f = open_tax_data(cx);
    // 空库里没有人：登记两个，向导的核对步骤才有行
    people(&f.service, 2);
    let (window, page) = (f.window, &f.page);
    let year = hr_ui::pages::pay::tax_data::default_year();
    let as_of = hr_ui::pages::pay::tax_data::default_as_of();
    let wizard = open_wizard(&f, cx);
    to_verify(window, cx);
    // 向导里的人按工号排：头两个就是清单里的第一、第二个
    let drafts = read(&wizard, cx, |wizard, _| wizard.drafts().to_vec());
    let (first, second) = (drafts[0].clone(), drafts[1].clone());
    let too_many = i32::from(as_of.0.month) + 1;

    // 第一个人：累计收入是负数（"保存并录下一人"只查是不是数，负数由领域层在保存时拦）
    enter_row(window, &wizard, ("-100.00", "", "", "", "1"), cx);
    // 第二个人：月份数超过截至月份当年过的月份数
    enter_row(
        window,
        &wizard,
        ("1000.00", "", "", "", &too_many.to_string()),
        cx,
    );
    assert_eq!(read(&wizard, cx, |wizard, _| wizard.entered_count()), 2);
    wizard_click(window, "opening-next", cx);
    assert_eq!(read(&wizard, cx, |wizard, _| wizard.step()), Step::Save);
    wizard_click(window, "opening-confirm", cx);

    // 整批不写：回到核对那一步
    assert_eq!(read(&wizard, cx, |wizard, _| wizard.step()), Step::Verify);
    assert!(
        f.service.tax_openings(year).expect("期初累计数").is_empty(),
        "整批不写"
    );
    assert!(opening_audit(&f.service).is_empty(), "没保存就没有日志");
    let problems = read(&wizard, cx, |wizard, _| wizard.row_problems().to_vec());
    assert_eq!(problems.len(), 2, "涉及两个人就两条：{problems:?}");
    assert!(
        problems
            .iter()
            .any(|line| line.contains("负数") && line.contains(&first.name)),
        "文字来自领域层、前面带着姓名和工号：{problems:?}"
    );
    assert!(
        problems
            .iter()
            .any(|line| line.contains("超过") && line.contains(&second.name)),
        "{problems:?}"
    );
    assert!(
        problems.iter().all(
            |line| line.contains(&format!("（{}）：", first.employee_no))
                || line.contains(&format!("（{}）：", second.employee_no))
        ),
        "每条前面是「某（工号）：」：{problems:?}"
    );

    // 按工号选中清单里排在最前的那个人；他那一行里不对的数描红
    let selected = read(&wizard, cx, |wizard, _| wizard.selected_index()).expect("选中一个人");
    let selected_no = read(&wizard, cx, |wizard, _| {
        wizard.drafts()[selected].employee_no.clone()
    });
    assert!(
        problems[0].contains(&format!("（{selected_no}）：")),
        "选中的是第一条原因里的那个人：{} / {selected_no}",
        problems[0]
    );
    let negative_first = problems[0].contains("负数");
    let (picked, other) = if negative_first {
        (&first, &second)
    } else {
        (&second, &first)
    };
    assert_eq!(
        read(&wizard, cx, |wizard, _| wizard.drafts()[selected].employee),
        picked.employee
    );
    let rejected = read(&wizard, cx, |wizard, _| wizard.rejected_fields().to_vec());
    assert_eq!(
        rejected,
        if negative_first {
            vec![FIELD_INCOME]
        } else {
            vec![FIELD_MONTHS]
        },
        "负数红那一项金额，月份数超了红月份数"
    );
    check(window, cx, |window, cx| {
        assert!(window.has_active_dialog(cx));
        let scoped = window.within("tax-opening-body");
        assert_eq!(scoped.find_all("table").len(), 1);
        assert!(
            scoped.find(ElementId::from(("row", selected))).selected() == Some(true),
            "人员表里选中的是他"
        );
        // 原因画在右边表单的最下面
        let line = window.find("opening-row-problem-0");
        assert!(line.visible(), "{line:?}");
        let line = line.bounds();
        let form = window.find("opening-row-form").bounds();
        assert!(
            line.top() >= form.bottom() - gpui_kit::px(1.) || line.top() >= form.top(),
            "原因应画在右边表单里：{line:?} / {form:?}"
        );
        let second = window.find("opening-row-problem-1");
        assert!(second.visible(), "两条都列出来：{second:?}");
        let pane = window.find("opening-form-pane").bounds();
        assert!(
            f32::from(line.left()) >= f32::from(pane.left()) - 1.
                && f32::from(line.right()) <= f32::from(pane.right()) + 1.,
            "原因在右边表单的宽度里：{line:?} / {pane:?}"
        );
    });
    // 被拒的数还在表单里，改起来不用重填
    let texts = read(&wizard, cx, |wizard, cx| wizard.row_texts(cx));
    let first_months = if negative_first {
        "1".to_string()
    } else {
        too_many.to_string()
    };
    assert_eq!(texts.months, first_months);
    assert_eq!(
        read(&wizard, cx, |wizard, _| wizard.row_problem_of(FIELD_INCOME)),
        None,
        "不是格式问题，字段下面不挂说明"
    );

    // 改好第一个人的：保存，下一个人轮到
    let (fix_field, fix_value) = if negative_first {
        (FIELD_INCOME, "100.00")
    } else {
        (FIELD_MONTHS, "1")
    };
    fill_row(window, &wizard, fix_field, fix_value, cx);
    assert!(
        !read(&wizard, cx, |wizard, _| wizard
            .rejected_fields()
            .contains(&fix_field)),
        "那一栏一改，描红就清掉"
    );
    wizard_click(window, "opening-save-row", cx);
    assert!(
        read(&wizard, cx, |wizard, _| wizard.row_problems().is_empty()),
        "保存并录下一人之后上一条原因清掉"
    );
    wizard_click(window, "opening-next", cx);
    wizard_click(window, "opening-confirm", cx);
    // 第二次保存：另一个人被拒，选中的是他
    assert_eq!(read(&wizard, cx, |wizard, _| wizard.step()), Step::Verify);
    assert!(
        f.service.tax_openings(year).expect("期初累计数").is_empty(),
        "还是整批不写"
    );
    let problems = read(&wizard, cx, |wizard, _| wizard.row_problems().to_vec());
    assert_eq!(problems.len(), 1, "只剩一个人：{problems:?}");
    let selected = read(&wizard, cx, |wizard, _| wizard.selected_index()).expect("选中一个人");
    assert_eq!(
        read(&wizard, cx, |wizard, _| wizard.drafts()[selected].employee),
        other.employee,
        "下一个人自然轮到"
    );
    // 被拒的那一栏描红
    let texts = read(&wizard, cx, |wizard, cx| wizard.row_texts(cx));
    assert_eq!(
        if negative_first {
            texts.months.as_str()
        } else {
            texts.income.as_str()
        },
        if negative_first {
            too_many.to_string()
        } else {
            "-100.00".to_string()
        },
        "他录的数还在表单里"
    );
    assert_eq!(
        read(&wizard, cx, |wizard, _| wizard.rejected_fields().to_vec()),
        if negative_first {
            vec![FIELD_MONTHS]
        } else {
            vec![FIELD_INCOME]
        }
    );

    // 改好了：全部写入，对话框关
    fill_row(
        window,
        &wizard,
        if negative_first {
            FIELD_MONTHS
        } else {
            FIELD_INCOME
        },
        if negative_first { "1" } else { "100.00" },
        cx,
    );
    wizard_click(window, "opening-save-row", cx);
    wizard_click(window, "opening-next", cx);
    wizard_click(window, "opening-confirm", cx);
    check(window, cx, |window, cx| {
        assert!(!window.has_active_dialog(cx), "都合法时保存之后对话框关掉");
    });
    let stored = f.service.tax_openings(year).expect("期初累计数");
    assert_eq!(stored.len(), 2);
    assert!(
        stored
            .iter()
            .all(|opening| opening.cumulative_income_cents >= 0
                && u64::from(opening.months_employed)
                    <= u64::try_from(i32::from(as_of.0.month)).expect("月份是正数"))
    );
    assert_eq!(opening_audit(&f.service).len(), 1);
    assert!(state(page, cx, |page, _| page.hints().is_empty()));
}

/// 截至期是 1 月也走得通。今天在 1 月时向导的默认截至期就是当年 1 月，而领域层拒绝"任职受雇月份数超过截至月份"；
/// `hr_domain::clock` 改不了日期，这里把截至期显式填成 1 月：服务层估的默认月份数不超过 1，照它录、月份数填 0 的录，
/// 都写得进去，截至期以第一步填的为准。
#[gpui_kit::test]
fn the_wizard_also_works_when_the_cut_off_is_january(cx: &mut TestAppContext) {
    let f = open_tax_data(cx);
    // 空库里没有人：登记两个，向导的核对步骤才有行
    people(&f.service, 2);
    let window = f.window;
    let year = hr_ui::pages::pay::tax_data::default_year();
    let january = TaxPeriod(YearMonth::new(year, 1).expect("年月有效"));
    let wizard = open_wizard(&f, cx);
    fill_pick(window, &wizard, FIELD_AS_OF, &january.display(), cx);
    to_verify(window, cx);
    assert_eq!(read(&wizard, cx, |wizard, _| wizard.step()), Step::Verify);
    let drafts = read(&wizard, cx, |wizard, _| wizard.drafts().to_vec());
    assert!(
        drafts
            .iter()
            .all(|draft| draft.months_employed_default <= 1),
        "截至 1 月，服务层估的任职受雇月份数不超过 1：{:?}",
        drafts
            .iter()
            .map(|draft| draft.months_employed_default)
            .collect::<Vec<_>>()
    );
    // 两个人：一个照截至期的月份录，一个月份数填 0、收入也是 0
    enter_row(
        window,
        &wizard,
        ("10000.00", "", "", "", &months_at_cut_off(january)),
        cx,
    );
    enter_row(window, &wizard, ("0.00", "", "", "", "0"), cx);
    assert_eq!(read(&wizard, cx, |wizard, _| wizard.entered_count()), 2);
    wizard_click(window, "opening-next", cx);
    assert_eq!(read(&wizard, cx, |wizard, _| wizard.step()), Step::Save);
    wizard_click(window, "opening-confirm", cx);
    check(window, cx, |window, cx| {
        assert!(
            !window.has_active_dialog(cx),
            "没有提醒，保存之后对话框关掉"
        );
    });
    let stored = f.service.tax_openings(year).expect("期初累计数");
    assert_eq!(stored.len(), 2, "两个人都写得进去");
    assert!(
        stored.iter().all(|opening| opening.as_of_month == january),
        "截至期以第一步填的为准"
    );
    assert!(
        stored.iter().all(|opening| opening.months_employed <= 1),
        "月份数不超过截至月份"
    );
}

/// 录过之后再打开向导：默认截至期沿用库里这一年录的那一期（不跟着今天的日期走），录过的人带出库里的数。
/// 把截至期换成更晚的一期之后：库里的旧数不再带出来，右边挂着"库里存的是截至 X 的累计数"的提醒、库里的数写在提醒里；
/// 只填一项存不进去，清空之后清单里没有他、保存按钮点不了，库里他那一条（截至期、五个数）一个字没变；
/// 按新的截至期把四个金额填全才存得进去，截至期这时才换成新的（是他明确按新口径重录的）；没动的那个人照旧。
#[gpui_kit::test]
fn reopening_the_wizard_keeps_the_cut_off_stored_for_the_year(cx: &mut TestAppContext) {
    let f = open_tax_data(cx);
    // 空库里没有人：登记两个，向导的核对步骤才有行
    people(&f.service, 3);
    let window = f.window;
    let year = hr_ui::pages::pay::tax_data::default_year();
    // 第一次截至 1 月，之后换成 2 月：不管今天是几月，2 月都比库里那一期晚
    let january = TaxPeriod(YearMonth::new(year, 1).expect("年月有效"));
    let later = TaxPeriod(YearMonth::new(year, 2).expect("年月有效"));

    // 第一次：两个人，截至期显式填成 1 月（月份数跟着取 1）
    let wizard = open_wizard(&f, cx);
    fill_pick(window, &wizard, FIELD_AS_OF, &january.display(), cx);
    to_verify(window, cx);
    let january_months = months_at_cut_off(january);
    enter_row(
        window,
        &wizard,
        ("10000.00", "", "", "", &january_months),
        cx,
    );
    enter_row(
        window,
        &wizard,
        ("20000.00", "100.00", "", "", &january_months),
        cx,
    );
    assert_eq!(read(&wizard, cx, |wizard, _| wizard.entered_count()), 2);
    let drafts = read(&wizard, cx, |wizard, _| wizard.drafts().to_vec());
    let (first, second) = (drafts[0].employee, drafts[1].employee);
    wizard_click(window, "opening-next", cx);
    wizard_click(window, "opening-confirm", cx);
    check(window, cx, |window, cx| {
        assert!(!window.has_active_dialog(cx), "第一次保存之后对话框关掉");
    });
    let first_stored = stored_of(&f.service, year, first).expect("第一个人存进去了");
    let second_stored = stored_of(&f.service, year, second).expect("第二个人存进去了");
    assert_eq!(first_stored.as_of_month, january);
    assert_eq!(second_stored.as_of_month, january);

    // 再打开：默认截至期是库里那一期。今天不是 1 月时它和"今天的上一期"不同，可见不是按今天算的（今天是 1 月时
    // 两者恰好都是 1 月，这里分不出来；"沿用库里的、不按今天算"由模块里的单元测试盖住）。带出库里的数（口径相同，没有提醒）
    let wizard = open_wizard(&f, cx);
    assert_eq!(
        read(&wizard, cx, |wizard, cx| wizard.as_of_text(cx)),
        january.display(),
        "默认截至期沿用库里这一年录的那一期"
    );
    to_verify(window, cx);
    // 只录了头两个人：向导停在第一个还没录的人上；换到第一个人，带出的是库里的数（口径相同，没有提醒）
    assert_eq!(
        read(&wizard, cx, |wizard, _| wizard.selected_index()),
        Some(2)
    );
    pick_row(window, &wizard, 0, cx);
    assert_eq!(
        read(&wizard, cx, |wizard, cx| wizard.row_texts(cx).income),
        "10000.00",
        "截至期和库里相同：带出库里的数"
    );
    assert_eq!(
        read(&wizard, cx, |wizard, cx| wizard.row_texts(cx).months),
        january_months
    );
    assert!(read(&wizard, cx, |wizard, _| wizard.stored_note()).is_none());

    // 换成更晚的一期（2 月）：库里的旧数不带出来，提醒里写着库里的数和"没有带出来"
    wizard_click(window, "opening-prev", cx);
    assert_eq!(read(&wizard, cx, |wizard, _| wizard.step()), Step::Pick);
    fill_pick(window, &wizard, FIELD_AS_OF, &later.display(), cx);
    to_verify(window, cx);
    assert_eq!(read(&wizard, cx, |wizard, _| wizard.step()), Step::Verify);
    pick_row(window, &wizard, 0, cx);
    assert_eq!(
        read(&wizard, cx, |wizard, _| wizard.selected_index()),
        Some(0)
    );
    let note = read(&wizard, cx, |wizard, _| wizard.stored_note()).expect("口径不同的提醒");
    assert!(
        note.contains(&format!("库里存的是截至 {}", january.display())),
        "{note}"
    );
    assert!(note.contains("没有带出来"), "{note}");
    assert!(note.contains("10,000.00"), "库里的数写在提醒里：{note}");
    assert!(
        note.contains(&format!("按截至 {}", later.display())),
        "{note}"
    );
    assert_eq!(
        read(&wizard, cx, |wizard, cx| wizard.row_texts(cx).income),
        "",
        "旧数没有带出来"
    );
    assert_eq!(
        read(&wizard, cx, |wizard, cx| wizard.row_texts(cx).months),
        months_at_cut_off(later),
        "月份数是按新的截至期估的默认值"
    );
    check(window, cx, |window, _| {
        let line = window.find("opening-stored-note");
        assert!(line.visible(), "{line:?}");
        let pane = window.find("opening-form-pane").bounds();
        let bounds = line.bounds();
        assert!(
            f32::from(bounds.right()) <= f32::from(pane.right()) + 1.,
            "提醒伸出了右边的表单：{bounds:?} / {pane:?}"
        );
    });

    // 只填累计收入一项：读不成，停在这个人上，累计专项扣除那一栏下面说明原因；进不了保存那一步
    fill_row(window, &wizard, FIELD_INCOME, "12000.00", cx);
    wizard_click(window, "opening-save-row", cx);
    assert_eq!(read(&wizard, cx, |wizard, _| wizard.step()), Step::Verify);
    assert_eq!(
        read(&wizard, cx, |wizard, _| wizard.selected_index()),
        Some(0)
    );
    assert_eq!(read(&wizard, cx, |wizard, _| wizard.entered_count()), 0);
    let problem = read(&wizard, cx, |wizard, _| {
        wizard.row_problem_of(FIELD_SPECIAL)
    })
    .expect("累计专项扣除还没填");
    assert!(problem.contains("要填"), "{problem}");
    wizard_click(window, "opening-next", cx);
    assert_eq!(
        read(&wizard, cx, |wizard, _| wizard.step()),
        Step::Verify,
        "库里已有他、金额没填全：进不了保存那一步"
    );
    check(window, cx, |window, _| {
        assert_problem_under(window, "opening-special-problem", "opening-special", "要填");
    });
    // 库里两条一个字没变
    assert_eq!(
        stored_of(&f.service, year, first),
        Some(first_stored.clone())
    );
    assert_eq!(
        stored_of(&f.service, year, second),
        Some(second_stored.clone())
    );

    // 清空：等于没填。进得了保存那一步，但清单是空的、保存按钮点不了；点了也不写
    fill_row(window, &wizard, FIELD_INCOME, "", cx);
    wizard_click(window, "opening-next", cx);
    assert_eq!(read(&wizard, cx, |wizard, _| wizard.step()), Step::Save);
    assert!(!read(&wizard, cx, |wizard, _| wizard.can_save()));
    assert!(
        read(&wizard, cx, |wizard, _| wizard.confirm_text()).contains("共 0 人"),
        "{}",
        read(&wizard, cx, |wizard, _| wizard.confirm_text())
    );
    check(window, cx, |window, _| {
        assert_eq!(
            window.find("opening-confirm").disabled(),
            Some(true),
            "清单是空的，保存按钮点不了"
        );
    });
    wizard_click(window, "opening-confirm", cx);
    assert_eq!(
        stored_of(&f.service, year, first),
        Some(first_stored.clone())
    );
    assert_eq!(
        stored_of(&f.service, year, second),
        Some(second_stored.clone())
    );

    // 回去按新的截至期填全：这才存得进去，截至期换成新的；没动的第二个人照旧
    wizard_click(window, "opening-prev", cx);
    assert_eq!(read(&wizard, cx, |wizard, _| wizard.step()), Step::Verify);
    let later_months = months_at_cut_off(later);
    enter_row(
        window,
        &wizard,
        ("12000.00", "100.00", "0.00", "0.00", &later_months),
        cx,
    );
    assert_eq!(read(&wizard, cx, |wizard, _| wizard.entered_count()), 1);
    wizard_click(window, "opening-next", cx);
    assert_eq!(read(&wizard, cx, |wizard, _| wizard.step()), Step::Save);
    // 没录的人数不含库里已有的那两个人（一个在清单里、一个这次没改）
    assert_eq!(
        read(&wizard, cx, |wizard, _| wizard.unentered_count()),
        drafts.len() - 2
    );
    assert_eq!(
        read(&wizard, cx, |wizard, _| wizard.confirm_text()),
        format!(
            "将保存 {year} 年截至 {} 的期初累计数：共 1 人；还有 {} 人没录，清单里没有的人不动。",
            later.display(),
            drafts.len() - 2
        )
    );
    wizard_click(window, "opening-confirm", cx);
    check(window, cx, |window, cx| {
        assert!(
            !window.has_active_dialog(cx),
            "没有提醒，保存之后对话框关掉"
        );
    });
    let first_after = stored_of(&f.service, year, first).expect("第一个人还在");
    assert_eq!(
        first_after.as_of_month, later,
        "按新的截至期重录全，截至期才换成新的"
    );
    assert_eq!(
        (
            first_after.cumulative_income_cents,
            first_after.cumulative_special_deduction_cents,
            first_after.cumulative_extra_deduction_cents,
            first_after.cumulative_tax_cents,
        ),
        (1_200_000, 10_000, 0, 0)
    );
    assert_eq!(
        stored_of(&f.service, year, second),
        Some(second_stored.clone()),
        "没动的人一个字没变"
    );
    assert_eq!(opening_audit(&f.service).len(), 2, "保存了两次");
}

/// 填了没点"保存并录下一人"、直接点"下一步"：填的那一行照样进清单；一个字没动的不进清单；库里有旧数、这次没改的
/// 也不进（保存之后库里他那一条一个字没变）。保存那一步写明还有几人没录。
#[gpui_kit::test]
fn what_was_typed_goes_into_the_list_on_next_and_untouched_people_do_not(cx: &mut TestAppContext) {
    let f = open_tax_data(cx);
    let window = f.window;
    let year = hr_ui::pages::pay::tax_data::default_year();
    let cut_off = hr_ui::pages::pay::tax_data::default_as_of();
    // 空库登记三个人：第一个马上会有库里的一条，第二个是要填的人，
    // 第三个留作"还没录"——确认框里"还有 N 人没录"那一句才会出现
    let both = people(&f.service, 3);
    let with_stored = both[0].clone();
    let _untouched = both[2].clone();
    f.service
        .save_tax_openings(
            year,
            vec![TaxOpening {
                id: TaxOpeningId(0),
                employee_id: with_stored.id,
                tax_year: year,
                as_of_month: cut_off,
                cumulative_income_cents: 3_000_000,
                cumulative_special_deduction_cents: 30_000,
                cumulative_extra_deduction_cents: 0,
                cumulative_tax_cents: 0,
                months_employed: u32::try_from(i32::from(cut_off.0.month)).expect("月份是正数"),
                source: String::new(),
                note: String::new(),
            }],
        )
        .expect("预置库里的期初累计数");
    let stored_before = stored_of(&f.service, year, with_stored.id).expect("库里已有他那一条");

    let wizard = open_wizard(&f, cx);
    to_verify(window, cx);
    let drafts = read(&wizard, cx, |wizard, _| wizard.drafts().to_vec());
    let total = drafts.len();
    assert_eq!(total, 3, "登记了三个人、每人一条");
    // 向导停在第一个还没录的人上（不是库里已有的那一个）
    let selected = read(&wizard, cx, |wizard, _| wizard.selected_index()).expect("选中一个人");
    let typed = drafts[selected].clone();
    assert_ne!(typed.employee, with_stored.id);
    assert!(!typed.recorded);
    assert!(
        drafts
            .iter()
            .any(|draft| draft.employee == with_stored.id && draft.recorded),
        "库里已有的那个人标成录过"
    );

    // 填了、不点"保存并录下一人"，直接点"下一步"
    fill_row(window, &wizard, FIELD_INCOME, "8000.00", cx);
    wizard_click(window, "opening-next", cx);
    assert_eq!(read(&wizard, cx, |wizard, _| wizard.step()), Step::Save);
    assert_eq!(read(&wizard, cx, |wizard, _| wizard.entered_count()), 1);
    assert_eq!(
        read(&wizard, cx, |wizard, _| wizard.entered())
            .into_iter()
            .map(|row| row.employee_id)
            .collect::<Vec<_>>(),
        vec![typed.employee],
        "清单里只有填过的那个人"
    );
    // 说明里写明还有几人没录：除了他，除了库里已有旧数的那个人
    let unentered = total - 2;
    assert_eq!(
        read(&wizard, cx, |wizard, _| wizard.unentered_count()),
        unentered
    );
    assert_eq!(
        read(&wizard, cx, |wizard, _| wizard.confirm_text()),
        format!(
            "将保存 {year} 年截至 {} 的期初累计数：共 1 人；还有 {unentered} 人没录，清单里没有的人不动。",
            cut_off.display()
        )
    );
    check(window, cx, |window, _| {
        let text = window.find("opening-confirm-text");
        assert!(text.visible(), "{text:?}");
        assert!(
            text.label()
                .unwrap_or_default()
                .contains(&format!("还有 {unentered} 人没录")),
            "画出来的说明里写明还有几人没录"
        );
    });
    wizard_click(window, "opening-confirm", cx);
    check(window, cx, |window, cx| {
        assert!(
            !window.has_active_dialog(cx),
            "没有提醒，保存之后对话框关掉"
        );
    });

    // 没动过的人没写进去；库里原有的那条一个字没变
    let after = f.service.tax_openings(year).expect("期初累计数");
    assert_eq!(after.len(), 2, "只有填过的那个人新写进去");
    let typed_row = after
        .iter()
        .find(|opening| opening.employee_id == typed.employee)
        .expect("填过的那个人存进去了");
    assert_eq!(typed_row.as_of_month, cut_off);
    assert_eq!(
        (
            typed_row.cumulative_income_cents,
            typed_row.cumulative_special_deduction_cents,
            typed_row.cumulative_extra_deduction_cents,
            typed_row.cumulative_tax_cents,
        ),
        (800_000, 0, 0, 0),
        "没填的金额是 0"
    );
    assert_eq!(
        after
            .iter()
            .find(|opening| opening.employee_id == with_stored.id),
        Some(&stored_before),
        "库里有旧数、这次没改的人：一个字没变"
    );
}

/// 填了却读不成的一行（累计收入写成"1万"）：点"保存并录下一人"停在这个人上、就地提示；换到别人再直接点"下一步"也走不到
/// 保存那一步——回到这个人上，原因挂在那一栏下面。这个人不会被悄悄从清单里拿掉；改对了才进得了保存那一步。
#[gpui_kit::test]
fn a_row_that_does_not_read_stays_on_the_check_step_until_it_is_fixed(cx: &mut TestAppContext) {
    let f = open_tax_data(cx);
    // 空库里没有人：登记两个，向导的核对步骤才有行
    people(&f.service, 2);
    let window = f.window;
    let year = hr_ui::pages::pay::tax_data::default_year();
    let wizard = open_wizard(&f, cx);
    to_verify(window, cx);
    let drafts = read(&wizard, cx, |wizard, _| wizard.drafts().to_vec());
    assert!(drafts.len() >= 2, "至少两个人才换得了人");
    let first = drafts[0].clone();
    assert_eq!(
        read(&wizard, cx, |wizard, _| wizard.selected_index()),
        Some(0)
    );

    // 第一个人：累计收入写成了"1万"。点"保存并录下一人"停在这个人上
    fill_row(window, &wizard, FIELD_INCOME, "1万", cx);
    wizard_click(window, "opening-save-row", cx);
    assert_eq!(
        read(&wizard, cx, |wizard, _| wizard.selected_index()),
        Some(0),
        "读不成就不换人"
    );
    assert_eq!(read(&wizard, cx, |wizard, _| wizard.entered_count()), 0);
    let problem =
        read(&wizard, cx, |wizard, _| wizard.row_problem_of(FIELD_INCOME)).expect("累计收入的问题");
    assert!(problem.contains("累计收入"), "{problem}");

    // 换到第二个人（一个字没填），直接点"下一步"：走不到保存那一步，回到读不成的那个人的行上
    pick_row(window, &wizard, 1, cx);
    assert_eq!(
        read(&wizard, cx, |wizard, _| wizard.selected_index()),
        Some(1)
    );
    wizard_click(window, "opening-next", cx);
    assert_eq!(
        read(&wizard, cx, |wizard, _| wizard.step()),
        Step::Verify,
        "有人填了却读不成：走不到保存那一步"
    );
    assert_eq!(
        read(&wizard, cx, |wizard, _| wizard.selected_index()),
        Some(0),
        "回到读不成的那个人的行上"
    );
    assert_eq!(read(&wizard, cx, |wizard, _| wizard.entered_count()), 0);
    assert_eq!(
        read(&wizard, cx, |wizard, cx| wizard.row_texts(cx).income),
        "1万",
        "填的字还在，改起来不用重填"
    );
    assert!(
        read(&wizard, cx, |wizard, _| wizard.row_problem_of(FIELD_INCOME)).is_some(),
        "原因挂在这一栏下面"
    );
    check(window, cx, |window, cx| {
        assert!(window.has_active_dialog(cx));
        assert_problem_under(
            window,
            "opening-income-problem",
            "opening-income",
            "读不成的那一栏",
        );
        assert!(
            window.find("opening-save-row").visible(),
            "还停在核对那一步"
        );
    });
    assert!(
        f.service.tax_openings(year).expect("期初累计数").is_empty(),
        "什么都没写"
    );

    // 改对了：填过的这一行进得了保存那一步；第二个人没动、不在清单里
    fill_row(window, &wizard, FIELD_INCOME, "10000.00", cx);
    assert!(
        read(&wizard, cx, |wizard, _| wizard.row_problem_of(FIELD_INCOME)).is_none(),
        "那一栏一改，说明就清掉"
    );
    wizard_click(window, "opening-next", cx);
    assert_eq!(read(&wizard, cx, |wizard, _| wizard.step()), Step::Save);
    assert_eq!(read(&wizard, cx, |wizard, _| wizard.entered_count()), 1);
    assert_eq!(
        read(&wizard, cx, |wizard, _| wizard.entered())
            .into_iter()
            .map(|row| row.employee_id)
            .collect::<Vec<_>>(),
        vec![first.employee],
    );
}

// ---------------------------------------------------------------------------
// 表格的高度
// ---------------------------------------------------------------------------

/// 列表的表格有真正的高度（不是只剩表头）、第 0 行画出来了；底部操作行、参考标准那行小字、表头都在窗口里；
/// 起始的税款所属期还没到的那一条标成"未开始"。新增对话框里各个字段和按钮都在窗口里够得着。
#[gpui_kit::test]
fn the_table_gets_real_height(cx: &mut TestAppContext) {
    let f = open_tax_data(cx);
    let (window, page) = (f.window, &f.page);
    let who = people(&f.service, 3);
    add_deduction(
        &f.service,
        who[0].id,
        CHILD_EDUCATION,
        "2000.00",
        month_after(-12),
        None,
    );
    add_deduction(
        &f.service,
        who[1].id,
        HOUSING_RENT,
        "1500.00",
        month_after(-3),
        Some(month_after(9)),
    );
    let upcoming = add_deduction(
        &f.service,
        who[2].id,
        CHILD_EDUCATION,
        "1000.00",
        month_after(1),
        None,
    );
    touch_hub(&f.shell, cx);
    for _ in 0..4 {
        frame(window, cx);
    }
    let upcoming_row = state(page, cx, |page, _| page.row_of(upcoming.id)).expect("在表里");
    assert_eq!(
        state(page, cx, |page, _| page.row_state(upcoming_row)),
        Some(RecordState::Upcoming),
        "起始的税款所属期还没到：未开始"
    );
    check(window, cx, |window, _| {
        let tables = window.find_all("table");
        assert_eq!(tables.len(), 1, "个税资料页只有一张表");
        let height = f32::from(tables[0].bounds().size.height);
        assert!(
            height >= MIN_TABLE_HEIGHT,
            "画出来的表格只有 {height}px 高，数据行没有地方画"
        );
        assert!(
            !window.find_all(ElementId::from(("row", 0usize))).is_empty(),
            "第 0 行没有画出来"
        );
        // 底部操作行整个在窗口里，提示和两个按钮都画出来；参考标准那行小字也在
        let footer = window.find("tax-footer").bounds();
        assert!(
            f32::from(footer.bottom()) <= WINDOW_HEIGHT,
            "底部操作行伸出了窗口：{footer:?}"
        );
        assert!(window.find("tax-hint").visible());
        assert!(window.find("tax-void").visible());
        assert!(window.find("tax-edit").visible());
        assert!(window.find("tax-reference-note").visible());
        // 前五列的表头（后面的列要横向滚动才看得到）
        for col in 0..5usize {
            assert!(
                window.find(ElementId::from(("col-header", col))).visible(),
                "第 {col} 列的表头没有画出来"
            );
        }
        assert!(window.try_find("tax-empty").is_none());
    });

    open_add(window, cx);
    fill_all(
        window,
        page,
        &[
            (Some(who[0].id), FIELD_KIND, HOUSING_RENT),
            (None, FIELD_AMOUNT, "1200.00"),
            (None, FIELD_START_MONTH, &month_text(month_after(1))),
        ],
        cx,
    );
    check(window, cx, |window, _| {
        for id in [
            "tax-period-note",
            "tax-employee",
            "tax-kind",
            "tax-amount",
            "tax-amount-hint",
            "tax-from",
            "tax-to",
            "tax-note",
            "tax-save",
            "dialog-cancel",
        ] {
            let found = window.find(id);
            assert!(found.visible(), "{id} 要画出来：{found:?}");
            assert!(
                f32::from(found.bounds().bottom()) <= WINDOW_HEIGHT,
                "{id} 伸出了窗口：{:?}",
                found.bounds()
            );
        }
    });
}

// ---------------------------------------------------------------------------
// 无障碍叠画（AGENTS.md 第 10 节"无障碍激活才建树"；界面分册 6.1）
// ---------------------------------------------------------------------------

/// 激活无障碍之后画几帧；有重复编号时引擎里会 panic。
fn draw(window: AnyWindowHandle, cx: &mut TestAppContext) {
    let _unused = cx.update_window(window, |_, window, cx| {
        for _ in 0..3 {
            window.render_frame(cx);
        }
    });
}

/// 模拟读屏软件接入之后，把这一页的对话框逐个叠在页面上画：新增（空着的、带出错说明的几帧）、作废（原因空着的那一帧）、
/// 导入预览（有问题表的那一帧）、期初累计数向导（第一步、带人员表和就地提示的核对步、保存后有提醒的那一帧）。
/// 两层界面一起画时编号重复才会暴露。
#[gpui_kit::test]
fn dialogs_stack_on_the_page_with_unique_accessibility_ids(cx: &mut TestAppContext) {
    let f = open_tax_data(cx);
    let mut visual = VisualTestContext::from_window(f.window, cx);
    visual.simulate_accessibility_activation();
    let (window, page) = (f.window, &f.page);
    let who = people(&f.service, 2);
    // 空状态的那几帧
    draw(window, cx);

    let existing = add_deduction(
        &f.service,
        who[0].id,
        CHILD_EDUCATION,
        "2000.00",
        month_after(-12),
        None,
    );
    touch_hub(&f.shell, cx);
    settle(window, cx);
    draw(window, cx);

    // 新增：空着的、带出错说明的、填了几项的
    click(window, "tax-add", cx);
    draw(window, cx);
    click(window, "tax-save", cx);
    draw(window, cx);
    fill_all(
        window,
        page,
        &[
            (Some(who[1].id), FIELD_KIND, HOUSING_RENT),
            (None, FIELD_AMOUNT, "abc"),
            (None, FIELD_START_MONTH, &month_text(month_after(1))),
        ],
        cx,
    );
    draw(window, cx);
    click(window, "tax-save", cx);
    draw(window, cx);
    cancel_dialog(window, cx);
    draw(window, cx);

    // 作废：选中一行，叠上确认框，原因空着点确认（带出错说明）的那一帧
    let row = state(page, cx, |page, _| page.row_of(existing.id)).expect("在表里");
    let _unused = cx.update_window(window, |_, window, cx| {
        window.click(ElementId::from(("row", row)), cx);
    });
    draw(window, cx);
    click(window, "tax-void", cx);
    draw(window, cx);
    click(window, "tax-void-confirm", cx);
    draw(window, cx);
    cancel_dialog(window, cx);
    draw(window, cx);

    // 导入预览：有问题表的那一帧（页面的表和对话框的表同时画着）
    let mut rows = vec![import_row(
        &who[0].employee_no,
        &who[0].name,
        "住房租金",
        "1500.00",
        month_after(-1),
    )];
    rows.extend((0..6).map(|ix| {
        import_row(
            &format!("{MISSING_NO}{ix:02}"),
            "测试乙",
            "子女教育",
            "1000.00",
            month_after(-1),
        )
    }));
    let _preview = open_preview(&f, deduction_workbook("叠画.xlsx", &rows), cx);
    draw(window, cx);
    let _unused = cx.update_window(window, |_, window, cx| {
        window.click("tax-import-cancel", cx);
    });
    settle(window, cx);
    draw(window, cx);

    // 期初累计数向导：第一步；核对那一步（人员表叠在页面的表上，先带一条就地提示）；保存后有提醒的那一帧
    let wizard = open_wizard(&f, cx);
    draw(window, cx);
    to_verify(window, cx);
    draw(window, cx);
    fill_row(window, &wizard, FIELD_INCOME, "abc", cx);
    wizard_click(window, "opening-save-row", cx);
    draw(window, cx);
    // 改对了再录两个人：第一个人的累计已预扣税额比按累计收入算出来的还多
    enter_row(window, &wizard, ("10000.00", "", "", "600.00", "1"), cx);
    enter_row(
        window,
        &wizard,
        (
            "10000.00",
            "",
            "",
            "",
            &months_at_cut_off(hr_ui::pages::pay::tax_data::default_as_of()),
        ),
        cx,
    );
    draw(window, cx);
    wizard_click(window, "opening-next", cx);
    draw(window, cx);
    wizard_click(window, "opening-confirm", cx);
    draw(window, cx);
    assert!(read(&wizard, cx, |wizard, _| wizard.showing_warnings()));
    wizard_click(window, "opening-fix", cx);
    draw(window, cx);
}
