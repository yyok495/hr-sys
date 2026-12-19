//! 编造的示例数据：只给单元测试和界面测试用。
//!
//! 红线：真实员工数据不得进入代码、测试和仓库。这里的姓名、工号、身份证号、电话、地址全部是编造的，
//! 与任何真实单位、真实人员无关；身份证号用的是不存在的地址码 `000000`，校验位按规则算出来，
//! 这样示例数据也能通过系统的校验。正式运行时不写入这些数据（`HrService::open` 只预置字典）。

use std::path::{Path, PathBuf};

use hr_domain::civil::Date;
use hr_domain::dates::YearMonth;
use hr_domain::id_card::check_digit;
use hr_domain::model::codes;
use hr_domain::model::{
    Assessment, ChangeFields, Contract, Department, Education, Employee, EmployeeInput,
    EmploymentChange, ItemStatus, JobGrade, Position, Qualification, RecordId, RosterKind, Unit,
    UnitId,
};
use hr_domain::roster;
use hr_storage::repo;
use hr_storage::{Storage, StorageError};
use rust_xlsxwriter::{ExcelDateTime, Format, Workbook};

/// 一名示例员工的原始信息，合同、履历、考核由这里推出来。
struct Seed {
    no: &'static str,
    name: &'static str,
    department: &'static str,
    post: &'static str,
    grade: &'static str,
    category: &'static str,
    joined: &'static str,
    contract: SeedContract,
    /// `male` / `female`。
    gender: &'static str,
    birth: &'static str,
    work_start: &'static str,
    system_start: &'static str,
    native_place: &'static str,
    political_status: &'static str,
    /// (学历编码, 学位编码, 院校, 专业)；没有学位时学位编码留空。
    education: (&'static str, &'static str, &'static str, &'static str),
    /// (证书类别编码, 名称, 级别编码, 取得年月)。
    qualification: Option<(&'static str, &'static str, &'static str, &'static str)>,
    /// (日期, 原职务)：有一次职务调整。
    promotion: Option<(&'static str, &'static str)>,
    /// 身份证号顺序码的末三位（按性别调成奇数或偶数）。
    id_tail: u32,
    address: &'static str,
}

/// 示例种子里合同的三种情况。
enum SeedContract {
    /// 固定期限，到期日。
    Fixed(&'static str),
    OpenEnded,
    NotRecorded,
}

const SEEDS: &[Seed] = &[
    Seed {
        no: "E2018001",
        name: "张三丰",
        department: "总经办",
        post: "总经理",
        grade: "R11",
        category: "executive",
        joined: "2018-03-01",
        contract: SeedContract::OpenEnded,
        gender: "male",
        birth: "1985-09-11",
        work_start: "2011-07",
        system_start: "2014-09",
        native_place: "江苏南京",
        political_status: "party_member",
        education: ("bachelor", "bachelor", "示例大学", "金融学"),
        qualification: Some(("title", "高级经济师", "senior", "2020-12")),
        promotion: Some(("2021-03-01", "副总经理")),
        id_tail: 11,
        address: "某市某区示例路 11 号",
    },
    Seed {
        no: "E2019007",
        name: "李四方",
        department: "投资部",
        post: "部门经理",
        grade: "R7",
        category: "middle",
        joined: "2019-07-15",
        contract: SeedContract::Fixed("2027-06-30"),
        gender: "female",
        birth: "1988-04-12",
        work_start: "2011-07",
        system_start: "2014-09",
        native_place: "江苏苏州",
        political_status: "party_member",
        education: ("master", "master", "示例大学", "投资学"),
        qualification: Some(("title", "中级经济师", "intermediate", "2018-12")),
        promotion: Some(("2022-04-01", "主管")),
        id_tail: 27,
        address: "某市某区示例路 27 号",
    },
    Seed {
        no: "E2021012",
        name: "王小五",
        department: "财务部",
        post: "部门经理",
        grade: "R7",
        category: "middle",
        joined: "2021-02-01",
        contract: SeedContract::Fixed("2027-01-31"),
        gender: "male",
        birth: "1988-04-12",
        work_start: "2010-07",
        system_start: "2014-09",
        native_place: "江苏南京",
        political_status: "party_member",
        education: ("bachelor", "bachelor", "示例大学", "会计学"),
        qualification: Some(("title", "中级会计师", "intermediate", "2019-12")),
        promotion: Some(("2022-04-01", "主管")),
        id_tail: 18,
        address: "某市某区示例路 1 号",
    },
    Seed {
        no: "E2021015",
        name: "赵六",
        department: "财务部",
        post: "主管",
        grade: "R5",
        category: "staff",
        joined: "2021-05-10",
        contract: SeedContract::OpenEnded,
        gender: "male",
        birth: "1993-07-02",
        work_start: "2015-07",
        system_start: "2019-09",
        native_place: "江苏无锡",
        political_status: "party_member",
        education: ("bachelor", "bachelor", "示例学院", "财务管理"),
        qualification: Some(("title", "初级会计师", "assistant", "2017-12")),
        promotion: None,
        id_tail: 34,
        address: "某市某区示例路 34 号",
    },
    Seed {
        no: "E2022003",
        name: "钱七",
        department: "人力资源部",
        post: "主管",
        grade: "R5",
        category: "staff",
        joined: "2022-03-15",
        contract: SeedContract::Fixed("2027-05-14"),
        gender: "female",
        birth: "1990-12-03",
        work_start: "2013-07",
        system_start: "2018-09",
        native_place: "江苏南通",
        political_status: "party_member",
        education: ("bachelor", "bachelor", "示例大学", "人力资源管理"),
        qualification: Some((
            "certificate",
            "企业人力资源管理师",
            "intermediate",
            "2019-11",
        )),
        promotion: None,
        id_tail: 52,
        address: "某市某区示例路 52 号",
    },
    Seed {
        no: "E2022019",
        name: "孙八",
        department: "投资部",
        post: "专员",
        grade: "R3",
        category: "staff",
        joined: "2022-09-01",
        contract: SeedContract::Fixed("2026-12-28"),
        gender: "female",
        birth: "1996-03-18",
        work_start: "2019-07",
        system_start: "2020-09",
        native_place: "江苏扬州",
        political_status: "league_member",
        education: ("bachelor", "bachelor", "示例学院", "金融学"),
        qualification: None,
        promotion: None,
        id_tail: 60,
        address: "某市某区示例路 60 号",
    },
    Seed {
        no: "E2023005",
        name: "周九",
        department: "风控部",
        post: "专员",
        grade: "R3",
        category: "staff",
        joined: "2023-04-17",
        contract: SeedContract::Fixed("2028-04-16"),
        gender: "female",
        birth: "1997-11-08",
        work_start: "2020-07",
        system_start: "2021-09",
        native_place: "江苏常州",
        political_status: "party_member",
        education: ("master", "master", "示例大学", "经济法学"),
        qualification: Some(("certificate", "法律职业资格证书", "intermediate", "2022-09")),
        promotion: None,
        id_tail: 73,
        address: "某市某区示例路 73 号",
    },
    Seed {
        no: "E2023022",
        name: "吴十",
        department: "行政部",
        post: "助理",
        grade: "R2",
        category: "staff",
        joined: "2023-11-06",
        contract: SeedContract::Fixed("2026-12-20"),
        gender: "male",
        birth: "2000-05-20",
        work_start: "2023-07",
        system_start: "2023-11",
        native_place: "江苏镇江",
        political_status: "league_member",
        education: ("college", "", "示例职业学院", "行政管理"),
        qualification: None,
        promotion: None,
        id_tail: 81,
        address: "某市某区示例路 81 号",
    },
    Seed {
        no: "E2024011",
        name: "郑一一",
        department: "投资部",
        post: "专员",
        grade: "R3",
        category: "staff",
        joined: "2024-07-01",
        contract: SeedContract::Fixed("2027-06-30"),
        gender: "female",
        birth: "2001-08-15",
        work_start: "2024-07",
        system_start: "2024-07",
        native_place: "江苏泰州",
        political_status: "league_member",
        education: ("bachelor", "bachelor", "示例大学", "投资学"),
        qualification: None,
        promotion: None,
        id_tail: 96,
        address: "某市某区示例路 96 号",
    },
    Seed {
        no: "E2024030",
        name: "何二二",
        department: "风控部",
        post: "专员",
        grade: "R1",
        category: "staff",
        joined: "2024-10-14",
        contract: SeedContract::Fixed("2027-10-13"),
        gender: "male",
        birth: "2002-02-27",
        work_start: "2024-07",
        system_start: "2024-10",
        native_place: "江苏徐州",
        political_status: "masses",
        education: ("bachelor", "bachelor", "示例学院", "审计学"),
        qualification: None,
        promotion: None,
        id_tail: 104,
        address: "某市某区示例路 104 号",
    },
    Seed {
        no: "E2017012",
        name: "陈三七",
        department: "行政部",
        post: "主管",
        grade: "R5",
        category: "staff",
        joined: "2017-01-09",
        contract: SeedContract::OpenEnded,
        gender: "male",
        birth: "1986-12-19",
        work_start: "2009-07",
        system_start: "2013-09",
        native_place: "江苏盐城",
        political_status: "party_member",
        education: ("bachelor", "bachelor", "示例大学", "汉语言文学"),
        qualification: Some(("title", "中级档案管理员", "intermediate", "2018-10")),
        promotion: Some(("2020-07-01", "助理")),
        id_tail: 120,
        address: "某市某区示例路 120 号",
    },
    Seed {
        no: "E2020028",
        name: "卜四八",
        department: "财务部",
        post: "专员",
        grade: "R4",
        category: "staff",
        joined: "2020-08-03",
        contract: SeedContract::NotRecorded,
        gender: "male",
        birth: "1991-10-25",
        work_start: "2014-07",
        system_start: "2017-09",
        native_place: "江苏淮安",
        political_status: "masses",
        education: ("bachelor", "bachelor", "示例学院", "会计学"),
        qualification: Some(("title", "初级会计师", "assistant", "2016-12")),
        promotion: None,
        id_tail: 137,
        address: "某市某区示例路 137 号",
    },
];

/// 示例数据的部门（编码, 名称）。
const DEPARTMENTS: &[(&str, &str)] = &[
    ("D01", "总经办"),
    ("D02", "投资部"),
    ("D03", "财务部"),
    ("D04", "人力资源部"),
    ("D05", "风控部"),
    ("D06", "行政部"),
];
/// 示例数据的职务（编码, 名称）。
const POSITIONS: &[(&str, &str)] = &[
    ("P01", "总经理"),
    ("P02", "部门经理"),
    ("P03", "主管"),
    ("P04", "专员"),
    ("P05", "助理"),
];

/// 示例单位的全称和简称。
pub const COMPANY_NAME: &str = "示例公司";
pub const COMPANY_SHORT_NAME: &str = "示例";

/// 示例员工的人数。
pub fn employee_count() -> usize {
    SEEDS.len()
}

/// 按工号找到一个示例员工的姓名（测试断言用）。
pub fn name_of(no: &str) -> Option<&'static str> {
    SEEDS
        .iter()
        .find(|seed| seed.no == no)
        .map(|seed| seed.name)
}

/// 编一个能通过校验的示例身份证号：不存在的地址码 `000000` + 出生日期 + 顺序码 + 校验位。
/// 顺序码按性别取奇数（男）或偶数（女），和号码里读出来的性别一致。
pub fn sample_id_number(birth: &str, gender: &str, tail: u32) -> String {
    let sequence = if gender == "female" {
        tail & !1
    } else {
        tail | 1
    };
    let body = format!("000000{}{sequence:03}", birth.replace('-', ""));
    let check = check_digit(&body).expect("前 17 位都是数字");
    format!("{body}{check}")
}

fn day(text: &str) -> Date {
    hr_domain::dates::parse_day(text, "company_entry_date").expect("示例数据的日期有效")
}

/// 往一个空库里写入全部示例数据：先预置字典，再建单位、部门、职务、职级，最后登记员工和各自的明细。
pub fn populate(storage: &mut Storage, at: &str, by: &str) -> Result<(), StorageError> {
    crate::seed::apply(storage, at, by)?;
    let tx = storage.transaction()?;

    let mut company = Unit {
        id: UnitId(0),
        code: "HQ".to_string(),
        name: COMPANY_NAME.to_string(),
        short_name: COMPANY_SHORT_NAME.to_string(),
        sort_order: 0,
        status: ItemStatus::Active,
    };
    repo::org::insert_unit(&tx, &mut company, at, by)?;
    let unit_id = company.id;

    let mut department_ids = Vec::new();
    for (order, (code, name)) in DEPARTMENTS.iter().enumerate() {
        let mut department = Department {
            id: hr_domain::model::DepartmentId(0),
            unit_id,
            parent_id: None,
            code: (*code).to_string(),
            name: (*name).to_string(),
            sort_order: order as u32,
            status: ItemStatus::Active,
        };
        repo::org::insert_department(&tx, &mut department, at, by)?;
        department_ids.push(department.id);
    }
    let department_id = |name: &str| {
        department_ids[DEPARTMENTS
            .iter()
            .position(|(_, found)| *found == name)
            .expect("示例数据的部门都在清单里")]
    };

    let mut position_ids = Vec::new();
    for (order, (code, name)) in POSITIONS.iter().enumerate() {
        let mut position = Position {
            id: hr_domain::model::PositionId(0),
            code: (*code).to_string(),
            name: (*name).to_string(),
            sort_order: order as u32,
            status: ItemStatus::Active,
        };
        repo::org::insert_position(&tx, &mut position, at, by)?;
        position_ids.push(position.id);
    }
    let position_id = |name: &str| {
        position_ids[POSITIONS
            .iter()
            .position(|(_, found)| *found == name)
            .expect("示例数据的职务都在清单里")]
    };

    // 职级 R1 到 R11；R7 是管理通道，其余是通用职级
    let mut grade_ids = Vec::new();
    for level in 1..=11 {
        let mut grade = JobGrade {
            id: hr_domain::model::JobGradeId(0),
            code: format!("R{level}"),
            name: format!("R{level}"),
            track: (level == 7).then(|| codes::job_track::MANAGEMENT.to_string()),
            sort_order: level,
            status: ItemStatus::Active,
        };
        repo::org::insert_job_grade(&tx, &mut grade, at, by)?;
        grade_ids.push(grade.id);
    }
    let grade_id = |code: &str| {
        grade_ids[code
            .trim_start_matches('R')
            .parse::<usize>()
            .expect("示例数据的职级是 R 加数字")
            - 1]
    };

    for seed in SEEDS {
        let joined = day(seed.joined);
        let joined_year = joined.year();
        let mut employee = Employee::new(EmployeeInput {
            employee_no: seed.no.to_string(),
            unit_id: Some(unit_id),
            name: seed.name.to_string(),
            gender: Some(seed.gender.to_string()),
            ethnicity: Some("ethnic_01".to_string()),
            native_place: seed.native_place.to_string(),
            birth_date: Some(day(seed.birth)),
            id_type: Some(codes::ID_TYPE_RESIDENT.to_string()),
            id_number: sample_id_number(seed.birth, seed.gender, seed.id_tail),
            political_status: Some(seed.political_status.to_string()),
            work_start_date: YearMonth::parse(seed.work_start),
            group_entry_date: YearMonth::parse(seed.system_start),
            company_entry_date: Some(joined),
            department_id: Some(department_id(seed.department)),
            position_id: Some(position_id(seed.post)),
            job_grade_id: Some(grade_id(seed.grade)),
            category_code: Some(seed.category.to_string()),
            employment_status: codes::status::ON_DUTY.to_string(),
            address: seed.address.to_string(),
            emergency_contact_name: "李某某".to_string(),
            emergency_contact_relationship: Some("spouse".to_string()),
            emergency_contact_phone: format!("138{:08}", seed.id_tail),
            remark: String::new(),
        });
        repo::employee::insert_employee(&tx, &mut employee, at, by)?;
        let id = employee.id;

        // 合同：固定期限写到到期日为止，无固定期限没有终止日，没登记的就不建
        let end_date = match seed.contract {
            SeedContract::Fixed(expires) => Some(day(expires)),
            SeedContract::OpenEnded => None,
            SeedContract::NotRecorded => None,
        };
        if !matches!(seed.contract, SeedContract::NotRecorded) {
            let mut contract = Contract {
                id: RecordId(0),
                employee_id: id,
                seq: 0,
                contract_type: if end_date.is_some() {
                    codes::contract_type::FIXED.to_string()
                } else {
                    codes::contract_type::OPEN_ENDED.to_string()
                },
                start_date: joined,
                end_date,
                voided: false,
            };
            repo::records::insert_contract(&tx, &mut contract, at, by)?;
        }

        let (level, degree, school, major) = seed.education;
        let mut education = Education {
            id: RecordId(0),
            employee_id: id,
            kind: codes::education_mode::FULL_TIME.to_string(),
            level: Some(level.to_string()),
            degree: (!degree.is_empty()).then(|| degree.to_string()),
            school: school.to_string(),
            major: major.to_string(),
            voided: false,
        };
        repo::records::insert_education(&tx, &mut education, at, by)?;

        if let Some((kind, name, level, obtained)) = seed.qualification {
            let mut qualification = Qualification {
                id: RecordId(0),
                employee_id: id,
                kind: kind.to_string(),
                name: name.to_string(),
                level: Some(level.to_string()),
                obtained_date: YearMonth::parse(obtained).and_then(|month| month.first_day()),
                expiry_date: None,
                voided: false,
            };
            repo::records::insert_qualification(&tx, &mut qualification, at, by)?;
        }

        // 入职后每年一条考核；2024 年优秀，其余合格（编造）
        for year in joined_year..=2025 {
            let mut assessment = Assessment {
                id: RecordId(0),
                employee_id: id,
                year,
                grade_code: if year == 2024 {
                    "excellent".to_string()
                } else {
                    "qualified".to_string()
                },
                voided: false,
            };
            repo::records::insert_assessment(&tx, &mut assessment, at, by)?;
        }

        // 履历：入职一条；有职务调整的再加一条（入职时的职务是调整前的那个）
        let first_post = seed.promotion.map_or(seed.post, |(_, from_post)| from_post);
        let mut onboard = EmploymentChange {
            id: RecordId(0),
            employee_id: id,
            change_type: codes::change_type::ONBOARD.to_string(),
            effective_date: joined,
            before: ChangeFields::default(),
            after: ChangeFields {
                department: Some(seed.department.to_string()),
                position: Some(first_post.to_string()),
                employment_status: Some("在岗".to_string()),
                ..ChangeFields::default()
            },
            reason: String::new(),
            operator: by.to_string(),
            created_at: String::new(),
        };
        repo::records::insert_change(&tx, &mut onboard, at)?;
        if let Some((date, from_post)) = seed.promotion {
            let mut change = EmploymentChange {
                id: RecordId(0),
                employee_id: id,
                change_type: codes::change_type::POSITION_CHANGE.to_string(),
                effective_date: day(date),
                before: ChangeFields {
                    position: Some(from_post.to_string()),
                    ..ChangeFields::default()
                },
                after: ChangeFields {
                    position: Some(seed.post.to_string()),
                    ..ChangeFields::default()
                },
                reason: "工作需要".to_string(),
                operator: by.to_string(),
                created_at: String::new(),
            };
            repo::records::insert_change(&tx, &mut change, at)?;
        }
    }

    repo::system::set_parameter(&tx, "company.name", COMPANY_NAME, None, "示例数据", at, by)?;
    repo::system::set_parameter(
        &tx,
        "company.short_name",
        COMPANY_SHORT_NAME,
        None,
        "示例数据",
        at,
        by,
    )?;
    tx.commit()?;
    Ok(())
}

// ---- 编造的导入测试文件 -------------------------------------------------

/// 写一个编造的导入测试文件（.xlsx）：三个名册工作表加一个说明表，和现有花名册的结构相同，
/// 里面有合并的部门单元格、三种日期写法、一格多条信息。给导入的集成测试生成夹具用。
/// `broken_id` 为真时第三个人的身份证号校验位是错的。返回文件的位置。
pub fn write_roster_workbook(path: &Path, broken_id: bool) -> PathBuf {
    let mut book = Workbook::new();
    let date_format = Format::new().set_num_format("yyyy-mm-dd");
    let plain = Format::new();
    let date =
        |year: u16, month: u8, day: u8| ExcelDateTime::from_ymd(year, month, day).expect("日期");

    // 在职名册：部门是合并单元格，日期有三种写法，一格装多条信息
    let sheet = book.add_worksheet();
    sheet.set_name("在职").expect("工作表名");
    let headers = roster::columns(RosterKind::Active, "进入上级体系时间");
    let col = |key: &str| {
        headers
            .iter()
            .position(|column| column.key == key)
            .expect("有这一列") as u16
    };
    let last = (headers.len() - 1) as u16;
    sheet
        .merge_range(
            0,
            0,
            0,
            last,
            "某公司在职人员名册（截止2026年11月30日）",
            &plain,
        )
        .expect("标题");
    for (index, column) in headers.iter().enumerate() {
        sheet
            .write_string(1, index as u16, &column.header)
            .expect("表头");
    }
    let text = |sheet: &mut rust_xlsxwriter::Worksheet, row: u32, key: &str, value: &str| {
        sheet.write_string(row, col(key), value).expect("写一格");
    };
    let real_date =
        |sheet: &mut rust_xlsxwriter::Worksheet, row: u32, key: &str, value: ExcelDateTime| {
            sheet
                .write_datetime_with_format(row, col(key), value, &date_format)
                .expect("写日期");
        };
    // 第一、二个人的部门是同一个合并单元格，只有第一行有字
    sheet
        .merge_range(2, col("department"), 3, col("department"), "财务部", &plain)
        .expect("合并部门");
    text(sheet, 2, "position", "部门经理");
    text(sheet, 2, "grade", "R7（管理）");
    text(sheet, 2, "category", "中层");
    text(sheet, 2, "name", "测试甲");
    text(sheet, 2, "gender", "女");
    text(sheet, 2, "ethnicity", "汉族");
    text(sheet, 2, "native_place", "江苏南京");
    text(
        sheet,
        2,
        "id_number",
        &sample_id_number("1988-04-12", "female", 12),
    );
    real_date(sheet, 2, "birth_date", date(1988, 4, 12));
    text(sheet, 2, "work_start", "2010.05");
    text(sheet, 2, "group_entry", "2014年9月");
    text(sheet, 2, "company_entry", "2019-07-15");
    text(sheet, 2, "political", "中共党员");
    text(sheet, 2, "full_time", "大学本科/经济学学士");
    text(sheet, 2, "full_time_school", "示例大学 金融学");
    text(sheet, 2, "in_service", "—");
    text(sheet, 2, "titles", "中级会计师\n高级经济师");
    text(sheet, 2, "certificates", "CPA、CFA");
    text(sheet, 2, "status", "在岗");
    text(sheet, 2, "contract_0", "2019-07-15--2022-07-14");
    text(sheet, 2, "contract_1", "2022-07-15--无固定期限");
    text(sheet, 2, "address", "某市某区示例路 8 号");
    text(sheet, 2, "contact", "李某某 13800002222");

    text(sheet, 3, "position", "主管");
    text(sheet, 3, "grade", "R5");
    text(sheet, 3, "category", "员工");
    text(sheet, 3, "name", "测试乙");
    text(sheet, 3, "gender", "男");
    real_date(sheet, 3, "birth_date", date(1990, 5, 20));
    text(sheet, 3, "work_start", "2013年7月");
    text(sheet, 3, "group_entry", "2016.03");
    real_date(sheet, 3, "company_entry", date(2021, 3, 1));
    text(sheet, 3, "political", "群众");
    text(sheet, 3, "full_time", "硕士研究生 管理学硕士");
    text(sheet, 3, "full_time_school", "示例理工大学（会计学）");
    text(sheet, 3, "status", "待岗");
    text(sheet, 3, "contract_0", "2021-03-01--2024-02-29");
    text(
        sheet,
        3,
        "id_number",
        &sample_id_number("1990-05-20", "male", 5),
    );

    // 第三个人：库里的部门、职务、职级都没有，靠"自动新增"
    let right = sample_id_number("1995-11-03", "female", 3);
    let third = if broken_id {
        with_wrong_check_digit(&right)
    } else {
        right
    };
    text(sheet, 4, "department", "投资部");
    text(sheet, 4, "position", "职员");
    text(sheet, 4, "grade", "P3");
    text(sheet, 4, "category", "技术骨干");
    text(sheet, 4, "name", "测试丙");
    text(sheet, 4, "gender", "女");
    text(sheet, 4, "id_number", &third);
    real_date(sheet, 4, "birth_date", date(1995, 11, 3));
    text(sheet, 4, "work_start", "2017.07");
    text(sheet, 4, "company_entry", "2025-01-06");
    text(sheet, 4, "political", "共青团员");
    text(sheet, 4, "full_time", "大学专科");
    text(sheet, 4, "full_time_school", "示例职业学院");
    text(sheet, 4, "in_service", "大学本科/学士");
    text(sheet, 4, "in_service_school", "示例开放大学 工商管理");
    text(sheet, 4, "certificates", "中级经济师");
    text(sheet, 4, "contract_0", "2025-01-06--2028-01-05");

    // 离职花名册
    let sheet = book.add_worksheet();
    sheet.set_name("离职").expect("工作表名");
    let headers = roster::columns(RosterKind::Left, "进入上级体系时间");
    let col = |key: &str| {
        headers
            .iter()
            .position(|column| column.key == key)
            .expect("有这一列") as u16
    };
    sheet
        .merge_range(
            0,
            0,
            0,
            (headers.len() - 1) as u16,
            "某公司离职人员花名册（2026年1月—9月）",
            &plain,
        )
        .expect("标题");
    for (index, column) in headers.iter().enumerate() {
        sheet
            .write_string(1, index as u16, &column.header)
            .expect("表头");
    }
    for (row, name, reason, note, amount) in [
        (2u32, "测试丁", "辞职", "支付 1.5万元", Some(15000)),
        (3, "测试戊", "退休", "无", None),
    ] {
        sheet
            .write_string(row, col("department"), "行政部")
            .expect("写一格");
        sheet
            .write_string(row, col("position"), "职员")
            .expect("写一格");
        sheet.write_string(row, col("name"), name).expect("写一格");
        sheet
            .write_string(row, col("category"), "员工")
            .expect("写一格");
        sheet
            .write_string(row, col("reason"), reason)
            .expect("写一格");
        sheet
            .write_string(row, col("first_contract"), "2015-04-01")
            .expect("写一格");
        sheet
            .write_datetime_with_format(row, col("leave_date"), date(2026, 3, 31), &date_format)
            .expect("写日期");
        sheet
            .write_string(row, col("assessments"), "2024年合格；2025年优秀")
            .expect("写一格");
        sheet
            .write_string(row, col("severance_note"), note)
            .expect("写一格");
        if let Some(amount) = amount {
            sheet
                .write_number(row, col("severance_amount"), amount)
                .expect("写金额");
        }
    }

    // 内退花名册
    let sheet = book.add_worksheet();
    sheet.set_name("内退").expect("工作表名");
    let headers = roster::columns(RosterKind::EarlyRetired, "进入上级体系时间");
    let col = |key: &str| {
        headers
            .iter()
            .position(|column| column.key == key)
            .expect("有这一列") as u16
    };
    sheet
        .merge_range(
            0,
            0,
            0,
            (headers.len() - 1) as u16,
            "某公司内退人员花名册（截止2026年11月30日）",
            &plain,
        )
        .expect("标题");
    for (index, column) in headers.iter().enumerate() {
        sheet
            .write_string(1, index as u16, &column.header)
            .expect("表头");
    }
    for (key, value) in [
        ("department", "财务部"),
        ("position", "出纳"),
        ("name", "测试己"),
        ("start_date", "2023-06-01"),
    ] {
        sheet.write_string(2, col(key), value).expect("写一格");
    }
    sheet
        .write_number(2, col("allowance_before_tax"), 3200.5)
        .expect("写金额");
    sheet
        .write_number(2, col("allowance_after_tax"), 2800)
        .expect("写金额");

    // 一个不是名册的表
    let sheet = book.add_worksheet();
    sheet.set_name("说明").expect("工作表名");
    sheet
        .write_string(0, 0, "这一页是说明，不是名册")
        .expect("写一格");

    book.save(path).expect("保存测试文件");
    path.to_path_buf()
}

/// 把一个对的身份证号的校验位改错（`X` 改成 `0`，数字加一）。
fn with_wrong_check_digit(number: &str) -> String {
    let (body, check) = number.split_at(17);
    let wrong = match check {
        "X" => '0',
        other => (b'0' + (other.as_bytes()[0] + 1 - b'0') % 10) as char,
    };
    format!("{body}{wrong}")
}
