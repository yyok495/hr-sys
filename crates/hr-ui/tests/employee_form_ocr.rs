//! 登记新员工表单里的"识别入职表"：识别结果填进对应的栏目、把握不够大的项挂着提醒、
//! 内容一改提醒就消失；真实照片走后台线程识别的完整过程。
//!
//! 照片是照着打印模板渲染的样张，内容全部编造（和 `hr-app` 的识别测试用同一张）。
//! 示例数据里的部门、字典取值也是编造的。

#![cfg(windows)]

mod common;

use gpui_kit::test::TestWindowExt;
use gpui_kit::{App, AppContext, Entity, TestAppContext};
use hr_app::ocr::{Field, Recognition, RecognizedField};
use hr_ui::AppShell;

use common::open_shell;

/// 测试数据目录名的前缀。
const PREFIX: &str = "hr_sys_ui_ocr_";

/// 编造的样张（楷体渲染的入职表）和识别组件的运行库。
const SAMPLE: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../hr-app/tests/fixtures/onboarding_kaiti.png"
);
const RUNTIME: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../assets/ocr/onnxruntime.dll"
);

fn employees_page(
    shell: &Entity<AppShell>,
    cx: &App,
) -> Entity<hr_ui::pages::employees::EmployeesPage> {
    shell.read(cx).pages().employees.clone()
}

/// 照着真实识别结果的样子编的一份结果（人是编造的）。
fn sample_recognition(department: &str) -> Recognition {
    let found = |field: Field, text: &str, note: Option<&str>| RecognizedField {
        field,
        text: text.to_string(),
        confidence: if note.is_some() { 0.6 } else { 0.98 },
        note: note.map(str::to_string),
    };
    Recognition {
        fields: vec![
            found(
                Field::Name,
                "李明远",
                Some("识别的把握不大（约 60%），请对照原件核对"),
            ),
            found(Field::Gender, "male", None),
            found(Field::BirthDate, "1988-04-12", None),
            found(Field::Ethnicity, "汉", None),
            found(Field::PoliticalStatus, "群众", None),
            found(Field::EmergencyContact, "李某某", None),
            found(Field::Relationship, "父母", None),
            found(Field::IdNumber, "110101198804120010", None),
            found(Field::Address, "某市某区示例路8号", None),
            found(Field::WorkStartDate, "2010-05", None),
            found(Field::Department, department, None),
            // 样例数据里没有这个职务：不能乱填
            found(Field::Position, "综合部职员", None),
            found(
                Field::Category,
                "员工",
                Some("别的选项前面都是方框、只有“员工”不是，可能是勾在这里，请核对"),
            ),
        ],
        labels_found: 15,
        missing: vec!["工号".to_string(), "进入本公司".to_string()],
        unplaced: vec![("联系电话".to_string(), "13800002222".to_string())],
        notes: vec![
            "这些内容认出来了，但登记表单里没有对应的栏目，需要的话请另外记下：联系电话 13800002222。"
                .to_string(),
            "有 2 项把握不够大（那一栏下面有橙色提示），请对照原件重点核对；其余填入的项也请过目一遍。"
                .to_string(),
        ],
    }
}

/// 识别结果填进对应的栏目：文字、日期、下拉（按名称对上编码）；把握不够大的项下面画着提醒；
/// 对不上下拉的项不乱填，在说明里点出来。
#[gpui_kit::test]
fn recognized_content_is_filled_in_and_weak_items_carry_a_hint(cx: &mut TestAppContext) {
    let (window, shell) = open_shell(PREFIX, cx);
    let page = cx.update(|cx| employees_page(&shell, cx));
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        page.update(cx, |page, cx| page.open_add(window, cx));
    });
    let recognition = sample_recognition("财务部");
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert!(
            window.try_find("employee-ocr").is_some(),
            "登记表单里要有识别入职表这一块"
        );
        assert!(
            window.try_find("employee-ocr-notes").is_none(),
            "还没识别时不该有结果说明"
        );
        page.update(cx, |page, cx| {
            page.apply_recognition(&recognition, window, cx)
        });
    });
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        let text = |field: &'static str| page.read(cx).field_text(field, cx);
        assert_eq!(text("name").as_deref(), Some("李明远"));
        assert_eq!(text("id_number").as_deref(), Some("110101198804120010"));
        assert_eq!(text("birth_date").as_deref(), Some("1988-04-12"));
        assert_eq!(text("work_start_date").as_deref(), Some("2010-05"));
        assert_eq!(text("address").as_deref(), Some("某市某区示例路8号"));
        // 下拉按名称对上编码，显示的还是名称
        assert_eq!(text("gender").as_deref(), Some("男"));
        assert_eq!(text("ethnicity").as_deref(), Some("汉族"));
        assert_eq!(text("political_status").as_deref(), Some("群众"));
        assert_eq!(
            text("emergency_contact_relationship").as_deref(),
            Some("父母")
        );
        assert_eq!(text("department").as_deref(), Some("财务部"));
        assert_eq!(text("category").as_deref(), Some("员工"));
        // 对不上下拉的职务不乱填
        assert_eq!(text("position").as_deref(), Some("（未填）"));
        // 把握不够大的两项，提醒画在字段下面
        assert!(
            window.try_find("emp-name-hint").is_some(),
            "姓名下面应有提醒"
        );
        assert!(
            window.try_find("emp-category-hint").is_some(),
            "人员类别下面应有提醒"
        );
        assert!(
            window.try_find("emp-id-number-hint").is_none(),
            "把握够大的项不挂提醒"
        );
        // 整体说明
        let notes = page.read(cx).recognition_notes(cx);
        assert!(notes[0].starts_with("已按入职表填入 12 项"), "{notes:?}");
        assert!(window.try_find("employee-ocr-notes").is_some());
        assert!(
            notes
                .iter()
                .any(|note| note.contains("职务认出是“综合部职员”")),
            "{notes:?}"
        );
        assert!(
            notes.iter().any(|note| note.contains("13800002222")),
            "{notes:?}"
        );
        assert!(
            notes
                .iter()
                .any(|note| note.contains("这些栏目没认出内容，请手工填写：进入本公司")),
            "{notes:?}"
        );
        // 工号留空会自动生成，不算"要手工填写"
        assert!(notes.iter().all(|note| !note.contains("工号")), "{notes:?}");
    });
    // 改了哪一项，只清哪一项的提醒
    let _unused = cx.update_window(window, |_, window, cx| {
        page.update(cx, |page, cx| page.fill("name", "李明远", window, cx));
    });
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert!(
            page.read(cx).hint_of("name", cx).is_none(),
            "改过的项不再提醒"
        );
        assert!(
            page.read(cx).hint_of("category", cx).is_some(),
            "没改的项提醒还在"
        );
    });
    // 说明看完了可以关掉（它占着表单顶上的地方）；各栏目下面的提醒不受影响
    let _unused = cx.update_window(window, |_, window, cx| {
        window.within("employee-ocr-notes").click("close", cx);
    });
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert!(
            window.try_find("employee-ocr-notes").is_none(),
            "说明应已收起"
        );
        assert!(
            window.try_find("employee-ocr").is_some(),
            "识别这一块本身还在"
        );
        assert!(page.read(cx).recognition_notes(cx).is_empty());
        assert!(page.read(cx).hint_of("category", cx).is_some());
        assert_eq!(
            page.read(cx).field_text("name", cx).as_deref(),
            Some("李明远")
        );
    });
}

/// 识别只在登记新员工时有；修改档案时内容早就填好了，不出这一块。
#[gpui_kit::test]
fn the_ocr_block_is_only_shown_when_registering(cx: &mut TestAppContext) {
    let (window, shell) = open_shell(PREFIX, cx);
    let page = cx.update(|cx| employees_page(&shell, cx));
    // 选中一个人再打开"修改"
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        let id = page.read(cx).visible_rows()[0].id;
        page.update(cx, |page, cx| page.select(id, cx));
        page.update(cx, |page, cx| page.open_edit(window, cx));
    });
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert!(
            window.try_find("employee-ocr").is_none(),
            "修改时不该有识别入职表这一块"
        );
    });
}

/// 真实照片的完整过程：识别放在后台线程，期间界面显示"正在识别"；做完结果填进表单。
#[gpui_kit::test]
fn a_photo_of_the_form_is_recognized_on_a_background_thread_and_filled_in(cx: &mut TestAppContext) {
    hr_app::ocr::load_runtime(std::path::Path::new(RUNTIME)).expect("加载识别组件");
    let bytes = std::fs::read(SAMPLE).expect("读样张");
    let (window, shell) = open_shell(PREFIX, cx);
    let page = cx.update(|cx| employees_page(&shell, cx));
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        page.update(cx, |page, cx| page.open_add(window, cx));
    });
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        page.update(cx, |page, cx| page.recognize_form_photo(bytes, window, cx));
    });
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert!(
            window.try_find("employee-ocr-running").is_some(),
            "识别期间要有提示"
        );
    });
    // 后台线程跑完、结果回到界面
    cx.executor().run_until_parked();
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert!(
            window.try_find("employee-ocr-running").is_none(),
            "做完之后提示消失"
        );
        let text = |field: &'static str| page.read(cx).field_text(field, cx);
        assert_eq!(text("name").as_deref(), Some("李明远"));
        assert_eq!(text("id_number").as_deref(), Some("110101198804120010"));
        assert_eq!(text("birth_date").as_deref(), Some("1988-04-12"));
        assert_eq!(text("gender").as_deref(), Some("男"));
        assert_eq!(text("ethnicity").as_deref(), Some("汉族"));
        assert_eq!(text("political_status").as_deref(), Some("群众"));
        assert_eq!(text("work_start_date").as_deref(), Some("2010-05"));
        assert_eq!(text("company_entry_date").as_deref(), Some("2026-03-16"));
        // 样例数据里没有"综合部""职员"：不乱填，说明里点出来
        assert_eq!(text("department").as_deref(), Some("请选择"));
        assert_eq!(text("position").as_deref(), Some("（未填）"));
        let notes = page.read(cx).recognition_notes(cx);
        assert!(
            notes.iter().any(|note| note.contains("部门认出是“综合部”")),
            "{notes:?}"
        );
        assert!(
            notes.iter().any(|note| note.contains("职务认出是“职员”")),
            "{notes:?}"
        );
        // 勾选是推出来的：人员类别、在岗状态下面挂着提醒
        assert!(window.try_find("emp-category-hint").is_some());
        assert!(window.try_find("emp-status-hint").is_some());
    });
}

/// 不是入职表的照片：说明原因，表单不动。
#[gpui_kit::test]
fn a_photo_that_is_not_the_form_is_reported_not_guessed(cx: &mut TestAppContext) {
    hr_app::ocr::load_runtime(std::path::Path::new(RUNTIME)).expect("加载识别组件");
    // 一张白图
    let blank = image::RgbImage::from_pixel(800, 1100, image::Rgb([255, 255, 255]));
    let mut bytes = Vec::new();
    image::DynamicImage::ImageRgb8(blank)
        .write_to(
            &mut std::io::Cursor::new(&mut bytes),
            image::ImageFormat::Png,
        )
        .expect("编码白图");
    let (window, shell) = open_shell(PREFIX, cx);
    let page = cx.update(|cx| employees_page(&shell, cx));
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        page.update(cx, |page, cx| page.open_add(window, cx));
    });
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        page.update(cx, |page, cx| page.recognize_form_photo(bytes, window, cx));
    });
    cx.executor().run_until_parked();
    let _unused = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert!(
            window.try_find("employee-ocr-problem").is_some(),
            "没认出来要有说明"
        );
        assert!(page.read(cx).field_text("name", cx).as_deref() == Some(""));
        assert!(page.read(cx).recognition_notes(cx).is_empty());
    });
}
