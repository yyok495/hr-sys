//! 可打印的《员工入职信息表》（Excel，A4 一页）。
//!
//! 版式为"方便识别"而设计（使用者 2026-12-20 决定，配合照片识别功能）：
//! 每一项都在带边框的格子里：标签一行，下面是加高的填写格（手写的字占得下）；枚举项写成勾选框
//! （□ 在职 □ 待岗）；身份证号一位一格——手写的人一位一格写正楷，识别时按格取字，比自由书写可靠得多。
//! 底部是人事填写区（工号、进入本公司时间、部门、职务），员工不用填。
//!
//! 整张表正好铺满 A4 去掉页边距后的宽度。超出了，Excel 的"缩放到一页"会把整张表缩小，
//! 手写不下、识别也难——所以改列宽、加栏目之前要先算一算总宽（见 [`COLUMNS`]、[`COLUMN_WIDTH`]）。
//!
//! 打印：导出后用 Excel / WPS 打开直接打印；页面设置已经固定成 A4 纵向、缩放到一页。
//!
//! 版式改动时要跟着核对照片识别（`crate::ocr`）：识别按这里的标签文字找格子。

use rust_xlsxwriter::{Format, FormatAlign, FormatBorder, Workbook, Worksheet};

use crate::error::AppError;

/// 工作表名（也是导出文件的建议文件名的一部分）。
pub const SHEET_NAME: &str = "入职信息表";

/// 一共 24 列，等宽。一行放得下 4 组（每组 6 列）；身份证一行放得下"标签 6 列 + 18 个数字格"。
pub const COLUMNS: u16 = 24;
/// 每列的宽度（Excel 的字符宽度单位）。24 列合计约 6.9 英寸，A4 去掉左右页边距后是 7.07 英寸。
const COLUMN_WIDTH: f64 = 3.2;
/// 一组"标签 | 填写"占的列数。
const GROUP_COLUMNS: u16 = 6;

/// 行高（磅）。填写行 34 磅约 12 毫米，手写的字占得下。
const TITLE_HEIGHT: f64 = 26.;
const NOTE_HEIGHT: f64 = 15.;
const LABEL_HEIGHT: f64 = 18.;
const FILL_HEIGHT: f64 = 34.;
const CHOICE_HEIGHT: f64 = 28.;

/// 一条横线：所有格子的边框。
fn bordered() -> Format {
    Format::new().set_border(FormatBorder::Thin)
}

/// 标签格：边框 + 居中。
fn label_format() -> Format {
    bordered().set_font_size(10).set_align(FormatAlign::Center)
}

/// 填写格：边框 + 稍大的字号，手写的字要占得下。
fn fill_format() -> Format {
    bordered().set_font_size(11)
}

/// 居中的填写格（勾选行、身份证的数字格）。
fn centered_fill_format() -> Format {
    fill_format().set_align(FormatAlign::Center)
}

/// 写到哪一行了：每取一行就设好它的高度、游标移到下一行。
struct Rows {
    next: u32,
}

impl Rows {
    /// 当前行的行号；把它的高度设成 `height`，游标移到下一行。
    fn take(&mut self, sheet: &mut Worksheet, height: f64) -> u32 {
        let row = self.next;
        sheet.set_row_height(row, height).expect("行高");
        self.next += 1;
        row
    }
}

/// 一行四个格子，每个占 6 列。
fn four_cells(sheet: &mut Worksheet, row: u32, texts: [&str; 4], format: &Format) {
    for (index, text) in texts.iter().enumerate() {
        let column = index as u16 * GROUP_COLUMNS;
        sheet
            .merge_range(row, column, row, column + GROUP_COLUMNS - 1, text, format)
            .expect("合并格子");
    }
}

/// 一行两个格子：标签占 6 列（居中），填写占其余 18 列。
fn wide_row(sheet: &mut Worksheet, row: u32, name: &str, value: &str, format: &Format) {
    sheet
        .merge_range(row, 0, row, GROUP_COLUMNS - 1, name, &label_format())
        .expect("标签");
    sheet
        .merge_range(row, GROUP_COLUMNS, row, COLUMNS - 1, value, format)
        .expect("填写格");
}

/// 整行合并的一行说明文字。
fn note_row(sheet: &mut Worksheet, row: u32, text: &str) {
    sheet
        .merge_range(
            row,
            0,
            row,
            COLUMNS - 1,
            text,
            &Format::new().set_font_size(9).set_font_color("#777777"),
        )
        .expect("说明");
}

/// 生成《员工入职信息表》到 `path`（.xlsx），返回写出的路径。
pub fn write_onboarding_form(path: &std::path::Path) -> Result<std::path::PathBuf, AppError> {
    let mut book = Workbook::new();
    let sheet = book.add_worksheet();
    sheet
        .set_name(SHEET_NAME)
        .map_err(|error| AppError::message(format!("建表失败：{error}")))?;

    // A4（9）纵向，缩放到一页；页边距（英寸）：左右 0.6、上下 0.7、页眉页脚 0.3
    sheet.set_paper_size(9);
    sheet.set_print_fit_to_pages(1, 1);
    sheet.set_margins(0.6, 0.6, 0.7, 0.7, 0.3, 0.3);
    for column in 0..COLUMNS {
        sheet.set_column_width(column, COLUMN_WIDTH).expect("列宽");
    }

    let title = Format::new().set_font_size(16).set_bold();
    let label = label_format();
    let fill = fill_format();
    let centered = centered_fill_format();
    let mut rows = Rows { next: 0 };

    // 标题与填写说明
    let row = rows.take(sheet, TITLE_HEIGHT);
    sheet
        .merge_range(row, 0, row, COLUMNS - 1, "员工入职信息表", &title)
        .expect("标题");
    let row = rows.take(sheet, NOTE_HEIGHT);
    note_row(
        sheet,
        row,
        "请用黑色签字笔正楷填写；勾选项在对应的□里打√；日期按  年 月 日 写。本表由 HR_SYS 生成。",
    );
    rows.take(sheet, 8.);

    // 员工填写的部分：标签一行、填写一行
    let row = rows.take(sheet, LABEL_HEIGHT);
    four_cells(
        sheet,
        row,
        ["姓    名", "性    别", "出生日期", "民    族"],
        &label,
    );
    let row = rows.take(sheet, FILL_HEIGHT);
    // 出生日期格里的提示别印太宽：这一格只有 1.7 英寸，空格留多了会被挤到旁边的格子里去
    four_cells(
        sheet,
        row,
        ["", "□ 男    □ 女", "    年     月     日", ""],
        &centered,
    );
    let row = rows.take(sheet, LABEL_HEIGHT);
    four_cells(
        sheet,
        row,
        ["政治面貌", "联系电话", "紧急联系人", "与本人关系"],
        &label,
    );
    let row = rows.take(sheet, FILL_HEIGHT);
    four_cells(sheet, row, ["", "", "", ""], &fill);

    // 身份证号：标签 + 一位一格 18 格（每格写一个空格占住位置，否则读表的库会把整行截掉）
    let row = rows.take(sheet, FILL_HEIGHT);
    sheet
        .merge_range(row, 0, row, GROUP_COLUMNS - 1, "居民身份证号", &label)
        .expect("身份证标签");
    for column in GROUP_COLUMNS..COLUMNS {
        sheet
            .write_string_with_format(row, column, " ", &centered)
            .expect("身份证格");
    }

    let row = rows.take(sheet, FILL_HEIGHT);
    wide_row(sheet, row, "现居住地址", "", &fill);

    let row = rows.take(sheet, LABEL_HEIGHT);
    four_cells(
        sheet,
        row,
        ["参加工作时间", "进入上级体系", "人员类别", "在岗状态"],
        &label,
    );
    let row = rows.take(sheet, FILL_HEIGHT);
    four_cells(
        sheet,
        row,
        [
            "      年    月",
            "      年    月",
            "□员工 □中层 □高管",
            "□在岗 □待岗 □内退",
        ],
        &centered,
    );

    let row = rows.take(sheet, CHOICE_HEIGHT);
    wide_row(
        sheet,
        row,
        "全日制学历",
        "□ 博士    □ 硕士    □ 本科    □ 大专    □ 中专/高中    □ 其他",
        &centered,
    );
    let row = rows.take(sheet, FILL_HEIGHT);
    wide_row(sheet, row, "毕业院校及专业", "", &fill);
    rows.take(sheet, 10.);

    // 人事填写区（员工不用填）
    let row = rows.take(sheet, NOTE_HEIGHT);
    note_row(sheet, row, "以下由人事填写，员工请勿填写");
    let row = rows.take(sheet, LABEL_HEIGHT);
    four_cells(
        sheet,
        row,
        ["工    号", "进入本公司", "部    门", "职    务"],
        &label,
    );
    let row = rows.take(sheet, FILL_HEIGHT);
    four_cells(sheet, row, ["", "      年    月    日", "", ""], &fill);

    let last_row = rows.next - 1;
    sheet
        .set_print_area(0, 0, last_row, COLUMNS - 1)
        .expect("打印区域");
    book.save(path)
        .map_err(|error| AppError::message(format!("保存入职表失败：{error}")))?;
    Ok(path.to_path_buf())
}
