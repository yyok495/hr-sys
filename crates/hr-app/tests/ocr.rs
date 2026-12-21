//! 入职表识别的真实流程：用样张把"图片 → 能填进登记表单的内容"整个走一遍。
//!
//! 样张在 `tests/fixtures/`，是照着打印模板的版式、用电脑字体渲染出来的，内容全部编造
//! （生成脚本的做法记在 AGENTS.md 第 10 节）。模型和运行库都编在程序里，所以这些测试不会因为
//! "环境里缺东西"而悄悄跳过。真实手写的效果要等使用者的手写样表来测；这里只保证流程本身是对的。

use hr_app::ocr::{self, Field};

/// 样张上编造的那个人。
const NAME: &str = "李明远";
/// 样张上编造的身份证号（校验位是对的）。
const ID_NUMBER: &str = "110101198804120010";

fn fixture(name: &str) -> Vec<u8> {
    std::fs::read(
        std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures")
            .join(name),
    )
    .unwrap_or_else(|error| panic!("读样张 {name}：{error}"))
}

/// 从仓库里的 assets 加载运行库（正式运行时是释放到本机再加载）。一个进程只加载一次。
fn load_runtime() {
    let dll =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/ocr/onnxruntime.dll");
    ocr::load_runtime(&dll).expect("加载运行库");
}

fn recognized() -> ocr::Recognition {
    load_runtime();
    ocr::recognize(&fixture("onboarding_kaiti.png")).expect("识别样张")
}

fn text_of(result: &ocr::Recognition, field: Field) -> String {
    result
        .field(field)
        .map(|found| found.text.clone())
        .unwrap_or_default()
}

/// 样张上认对的那些项。各张样张（正着、倒着、拍歪）都要认成这样。
fn assert_the_person_on_the_sample(result: &ocr::Recognition) {
    assert!(
        result.labels_found >= 18,
        "标签应基本都找到：{}",
        result.labels_found
    );
    assert_eq!(text_of(result, Field::Name), NAME);
    assert_eq!(
        text_of(result, Field::IdNumber),
        ID_NUMBER,
        "身份证一位一格，应 18 位全对"
    );
    // 号码通过了校验位，性别和出生日期从号码里来
    assert_eq!(text_of(result, Field::Gender), "male");
    assert_eq!(text_of(result, Field::BirthDate), "1988-04-12");
    assert_eq!(text_of(result, Field::Ethnicity), "汉");
    assert_eq!(text_of(result, Field::PoliticalStatus), "群众");
    assert_eq!(text_of(result, Field::EmergencyContact), "李某某");
    assert_eq!(text_of(result, Field::Address), "某市某区示例路8号");
    assert_eq!(text_of(result, Field::WorkStartDate), "2010-05");
    assert_eq!(text_of(result, Field::GroupEntryDate), "2014-09");
    assert_eq!(text_of(result, Field::CompanyEntryDate), "2026-03-16");
    assert_eq!(text_of(result, Field::Department), "综合部");
    assert_eq!(text_of(result, Field::Position), "职员");
    // 勾选是推出来的，一定要带着"请核对"
    assert_eq!(text_of(result, Field::Category), "员工");
    assert!(result.field(Field::Category).unwrap().note.is_some());
    assert_eq!(text_of(result, Field::EmploymentStatus), "在岗");
    assert!(
        result
            .field(Field::EmploymentStatus)
            .unwrap()
            .note
            .is_some()
    );
    // 档案里没有的栏目不填，但要说一声
    assert!(
        result
            .unplaced
            .iter()
            .any(|(label, text)| label == "联系电话" && text == "13800002222")
    );
    // 工号那格是空的：要么没认出内容、要么这个标签根本没找到，反正不能凭空填一个
    assert!(text_of(result, Field::EmployeeNo).is_empty());
}

#[test]
fn a_clean_photo_of_the_printed_form_is_recognized() {
    let result = recognized();
    assert_the_person_on_the_sample(&result);
    // 号码通过了校验位、没有哪一位是瞎猜的：身份证这一项不用提醒，性别也跟着不用提醒
    assert_eq!(result.field(Field::IdNumber).unwrap().note, None);
    assert_eq!(result.field(Field::Gender).unwrap().note, None);
    assert!(
        result.notes.iter().any(|note| note.contains("过目")),
        "整体上仍要提醒过目一遍"
    );
}

#[test]
fn an_upside_down_photo_is_turned_before_it_is_read() {
    load_runtime();
    let (result, inspection) =
        ocr::inspect(&fixture("onboarding_kaiti_upside_down.png")).expect("识别倒放的样张");
    assert_eq!(inspection.quarter_turns, 2, "倒放 180° 要转两次 90°");
    assert_the_person_on_the_sample(&result);
}

#[test]
fn a_tilted_photo_is_straightened_by_the_angle_of_its_text() {
    load_runtime();
    let (result, inspection) =
        ocr::inspect(&fixture("onboarding_kaiti_tilted.jpg")).expect("识别拍歪的样张");
    assert_eq!(inspection.quarter_turns, 0);
    assert!(
        (-3.0..-1.0).contains(&inspection.deskew_degrees),
        "样张顺时针歪了 1.8°，应反过来转回去，实际 {:?}",
        inspection.deskew_degrees
    );
    assert_the_person_on_the_sample(&result);
}

#[test]
fn a_blank_printed_form_finds_the_labels_but_no_values() {
    load_runtime();
    let result = ocr::recognize(&fixture("onboarding_blank.png")).expect("识别空表");
    assert!(
        result.labels_found >= 15,
        "空表上的标签应找得到：{}",
        result.labels_found
    );
    assert!(result.field(Field::Name).is_none());
    assert!(
        result.field(Field::IdNumber).is_none(),
        "空表不该凭空认出身份证号"
    );
    assert!(result.field(Field::BirthDate).is_none());
    assert!(result.missing.contains(&"姓名".to_string()));
    assert!(result.unplaced.is_empty());
}

#[test]
fn pictures_that_are_not_the_form_are_refused_with_a_reason() {
    load_runtime();
    // 一张白图
    let blank = image::RgbImage::from_pixel(800, 1100, image::Rgb([255, 255, 255]));
    let mut encoded = Vec::new();
    image::DynamicImage::ImageRgb8(blank)
        .write_to(
            &mut std::io::Cursor::new(&mut encoded),
            image::ImageFormat::Png,
        )
        .expect("编码白图");
    let error = ocr::recognize(&encoded).expect_err("白图不是入职表");
    assert!(error.to_string().contains("没认出入职表"), "{error}");
    // 不是图片的字节
    let error = ocr::recognize(b"this is not an image").expect_err("不是图片");
    assert!(error.to_string().contains("图片"), "{error}");
}

/// 认出来的名称对应下拉里的哪一项。
#[test]
fn recognized_names_are_matched_against_the_available_options() {
    let ethnicities = vec![
        ("han".to_string(), "汉族".to_string()),
        ("hui".to_string(), "回族".to_string()),
    ];
    assert_eq!(
        ocr::unique_option(&ethnicities, "汉").as_deref(),
        Some("han")
    );
    assert_eq!(ocr::unique_option(&ethnicities, "维"), None);
}
