//! 界面测试共用的小工具：临时目录里的示例数据服务、挂好外壳的无头窗口。
//!
//! 示例数据全部是编造的（见 `hr-app` 的 `sample` 模块），写在本进程专属的临时目录里，不碰真实数据文件。
//! 这里只放每个测试文件都用到的两样；个别文件才用的工具写在各自文件里，免得有的文件用不到。
//!
//! 注意：组件事件的订阅回调要等当前界面事务结束才触发，
//! 所以"触发事件"与"断言结果"要拆成两次独立的窗口操作。

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};

use gpui_kit::{AnyWindowHandle, AppContext, Entity, TestAppContext};
use hr_app::HrService;
use hr_ui::AppShell;

/// 建一个带编造示例数据的服务，数据写在本用例自己的临时目录里。
///
/// 目录名是 `prefix` + 进程号 + 序号。以前运行留下的目录（进程号不是本次的）在这里顺手清掉；
/// 本次运行的目录数据库文件一直被打开着，删不掉，留给下一次运行清。
///
/// `common` 被每个测试文件各自编译一份，有的文件用不到全部的辅助（比如只用空库的规则页用例），
/// 未用的那几个在这里统一放过。
#[allow(dead_code)]
pub fn sample_service(prefix: &str) -> Arc<HrService> {
    let dir = fresh_dir(prefix);
    let (service, _) = HrService::with_sample(dir, "界面测试").expect("在临时目录里建示例数据");
    service
}

/// 建一个**空库**服务（只有预置字典，没有示例数据）：示例库自带工资数据（WP39）之后，
/// 仍需要"零数据"场景（空状态、第一次新建、从空白开始填参数）的用例用它。
#[allow(dead_code)]
pub fn empty_service(prefix: &str) -> Arc<HrService> {
    let dir = fresh_dir(prefix);
    let (service, _) = HrService::open(dir, "界面测试").expect("在临时目录里建空库");
    service
}

/// 建一个"手工录工资"场景用的服务（S10）：**空库**（社保自动计算没有启用，K～P 还是手工列，
/// 界面上可以就地编辑）+ 一个单位、一个部门、24 名在岗员工（薪酬标准由各用例自己给）。
/// 人数和示例库的在岗人数一个量级：工资表的视口行为（行尾跳格、滚出视野就结束编辑）要靠
/// "表格比窗口高"才成立，三五个人测不出来。
///
/// 示例库（`sample_service`）S10 起先启用社保自动计算再建演示月份：K～P 变成按基数和比例算的
/// 计算列、名单里留着内退欠款 / 借调全额欠款这类社保演示——要手工录 K～P、断言提醒清单或
/// 封账确认框内容的工资表场景改用这里，免得和示例的社保数据搅在一起。
/// 人名、工号、身份证号全部编造（身份证号用不存在的地址码 `000000`）。
#[allow(dead_code)]
pub fn pay_service(prefix: &str) -> Arc<HrService> {
    let service = empty_service(prefix);
    let mut unit = hr_domain::model::Unit {
        id: hr_domain::model::UnitId(0),
        code: "PAYT".to_string(),
        name: "工资测试单位".to_string(),
        short_name: "工资测试".to_string(),
        sort_order: 0,
        status: hr_domain::model::ItemStatus::Active,
    };
    service.save_unit(&mut unit).expect("建单位");
    let mut department = hr_domain::model::Department {
        id: hr_domain::model::DepartmentId(0),
        unit_id: unit.id,
        parent_id: None,
        code: "PAYT01".to_string(),
        name: "工资测试部".to_string(),
        sort_order: 0,
        status: hr_domain::model::ItemStatus::Active,
    };
    service.save_department(&mut department).expect("建部门");
    let category = service
        .dict_options(hr_domain::model::codes::dict::PERSON_CATEGORY)
        .expect("人员类别的取值")
        .into_iter()
        .next()
        .expect("字典里至少有一个启用的人员类别")
        .0;
    let entry = hr_domain::dates::parse_day("2020-01-06", "date").expect("日期有效");
    for index in 0..24usize {
        let mut employee = hr_domain::model::Employee::new(hr_domain::model::EmployeeInput {
            employee_no: format!("E3099{:03}", index + 1),
            name: format!("测试{}号", index + 1),
            id_number: hr_app::sample::sample_id_number(
                "1990-01-01",
                if index % 2 == 0 { "male" } else { "female" },
                21 + index as u32 * 2,
            ),
            company_entry_date: Some(entry),
            first_entry_date: Some(entry),
            department_id: Some(department.id),
            category_code: Some(category.clone()),
            employment_status: hr_domain::model::codes::status::ON_DUTY.to_string(),
            address: "某市某区示例路 1 号".to_string(),
            emergency_contact_name: "李某某".to_string(),
            emergency_contact_relationship: Some("spouse".to_string()),
            emergency_contact_phone: format!("138{:08}", 21 + index),
            ..hr_domain::model::EmployeeInput::default()
        });
        service
            .save_employee(&mut employee)
            .expect("登记工资场景用的员工");
    }
    service
}

/// 测试专用的一个新临时目录：目录名是 `prefix` + 进程号 + 序号。以前运行留下的目录
/// （进程号不是本次的）在这里顺手清掉；本次运行的目录数据库文件一直被打开着，删不掉，留给下一次运行清。
fn fresh_dir(prefix: &str) -> PathBuf {
    static NEXT: AtomicU32 = AtomicU32::new(0);
    let mine = format!("{prefix}{}", std::process::id());
    if let Ok(entries) = std::fs::read_dir(std::env::temp_dir()) {
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            if name.starts_with(prefix) && !name.starts_with(&mine) {
                let _ = std::fs::remove_dir_all(entry.path());
            }
        }
    }
    std::env::temp_dir().join(format!("{mine}_{}", NEXT.fetch_add(1, Ordering::Relaxed)))
}

/// 打开一个 1366 × 768 的无头窗口并挂上应用外壳（示例数据）。
#[allow(dead_code)]
pub fn open_shell(prefix: &str, cx: &mut TestAppContext) -> (AnyWindowHandle, Entity<AppShell>) {
    cx.update(hr_ui::init);
    open_shell_with(sample_service(prefix), cx)
}

/// 打开一个 1366 × 768 的无头窗口并挂上应用外壳，用给定的服务；不初始化界面，
/// 调用前要先初始化过一次（同一个测试里再开一个连着同一个数据库的窗口时用它）。
pub fn open_shell_with(
    service: Arc<HrService>,
    cx: &mut TestAppContext,
) -> (AnyWindowHandle, Entity<AppShell>) {
    let mut shell = None;
    let window = cx.open_window(
        gpui_kit::size(gpui_kit::px(1366.), gpui_kit::px(768.)),
        |window, cx| {
            let view = cx.new(|cx| AppShell::new(service, Vec::new(), window, cx));
            shell = Some(view.clone());
            gpui_kit::base::Root::new(view, window, cx)
        },
    );
    (window.into(), shell.expect("the window ran its builder"))
}
