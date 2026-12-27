//! 编造的示例数据：只给单元测试和界面测试用。
//!
//! 红线：真实员工数据不得进入代码、测试和仓库。这里的姓名、工号、身份证号、电话、地址全部是编造的，
//! 与任何真实单位、真实人员无关；身份证号用的是不存在的地址码 `000000`，校验位按规则算出来，
//! 这样示例数据也能通过系统的校验。正式运行时不写入这些数据（`HrService::open` 只预置字典）。
//! 二期起还带工资示例（薪酬标准、个税资料、三个月份的工资表），见 [`pay`]，同样全部编造；
//! 二期第 2 步（S10）起还带社保公积金的示例（缴费参数、参保信息、缴费基数、启用自动计算），见 [`social`]。

mod pay;
mod social;

use std::path::{Path, PathBuf};

use hr_domain::civil::Date;
use hr_domain::dates::YearMonth;
use hr_domain::id_card::check_digit;
use hr_domain::model::codes;
use hr_domain::model::{
    Assessment, ChangeFields, ChangeRef, Contract, Department, DepartmentId, Departure,
    EarlyRetirement, Education, Employee, EmployeeId, EmployeeInput, EmploymentChange, ItemStatus,
    JobGrade, JobGradeId, Position, PositionId, Qualification, RecordId, RosterKind, Unit, UnitId,
};
use hr_domain::params::retirement_rules_json;
use hr_domain::retirement;
use hr_domain::roster;
use hr_storage::repo;
use hr_storage::repo::employee::EmployeeQuery;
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

/// 入职之后的经历。在岗的人没有这一项；另外几类是 2026-12-20 评审之后补的示例
/// （退休、离职、离职后复职、已作废），让演示版看得到新功能。全部编造。
enum SeedAfter {
    /// 办了退休：退休日期。
    Retired(&'static str),
    /// 辞职离开：离职日期。
    Left(&'static str),
    /// 离职后复职：(离职日期, 复职日期, 复职后的部门)。工号沿用，本公司工龄从复职之日起算。
    Rehired(&'static str, &'static str, &'static str),
    /// 重复登记，已作废。
    Voided,
    /// 在岗，设置了退休计划：(退休年龄类别编码, 计划退休日期, 确认日期, 备注)。退休提醒按计划日期算。
    RetirementPlan(&'static str, &'static str, &'static str, &'static str),
    /// 在岗，只明确了退休年龄类别、没设计划。女职工按 50 岁还是 55 岁退各地口径不同，系统不替人判断，
    /// 示例里由人事明确选一类。
    RetirementCategory(&'static str),
    /// 办了内退：(开始日期, 退休年龄类别编码)。类别为 `None` 表示没有设置。
    EarlyRetired(&'static str, Option<&'static str>),
    /// 二期工资示例（WP39）：上月 1 日起待岗。生效日期跟着示例月份走，`fill` 里按传入的时间推。
    StandbyFromLastMonth,
    /// 二期工资示例：本月 15 日辞职（当月离职、按在职天数折算的那个人）。
    LeavesThisMonth,
    /// 二期工资示例：本月 10 日入职（月中入职的那个人）。档案上的入职日期跟着示例月份走，
    /// 工号也跟着入职年份生成（`E` + 年份 + `0033`），`Seed::no` 里存的只是占位。
    JoinsThisMonth,
}

/// 入职之后另有经历的示例员工。
struct ExtraSeed {
    seed: Seed,
    after: SeedAfter,
}

const EXTRAS: &[ExtraSeed] = &[
    // 退休：1975 年 8 月出生的女职工，按现行政策 50 岁 4 个月退休
    ExtraSeed {
        seed: Seed {
            no: "E2003017",
            name: "邓五五",
            department: "行政部",
            post: "主管",
            grade: "R5",
            category: "staff",
            joined: "2003-07-01",
            contract: SeedContract::OpenEnded,
            gender: "female",
            birth: "1975-08-20",
            work_start: "1997-07",
            system_start: "2003-07",
            native_place: "江苏南京",
            political_status: "party_member",
            education: ("college", "", "示例职业学院", "行政管理"),
            qualification: None,
            promotion: None,
            id_tail: 150,
            address: "某市某区示例路 150 号",
        },
        after: SeedAfter::Retired("2025-12-20"),
    },
    // 辞职
    ExtraSeed {
        seed: Seed {
            no: "E2019004",
            name: "许六六",
            department: "投资部",
            post: "专员",
            grade: "R3",
            category: "staff",
            joined: "2019-04-15",
            contract: SeedContract::Fixed("2026-04-14"),
            gender: "male",
            birth: "1992-06-11",
            work_start: "2014-07",
            system_start: "2019-04",
            native_place: "江苏苏州",
            political_status: "masses",
            education: ("bachelor", "bachelor", "示例大学", "金融学"),
            qualification: None,
            promotion: None,
            id_tail: 162,
            address: "某市某区示例路 162 号",
        },
        after: SeedAfter::Left("2026-03-31"),
    },
    // 2023 年辞职、2025 年复职（换到了财务部）
    ExtraSeed {
        seed: Seed {
            no: "E2016008",
            name: "沈七七",
            department: "财务部",
            post: "专员",
            grade: "R3",
            category: "staff",
            joined: "2016-03-01",
            contract: SeedContract::Fixed("2028-08-31"),
            gender: "female",
            birth: "1991-03-25",
            work_start: "2013-07",
            system_start: "2016-03",
            native_place: "江苏常州",
            political_status: "league_member",
            education: ("bachelor", "bachelor", "示例学院", "会计学"),
            qualification: Some(("title", "初级会计师", "assistant", "2015-12")),
            promotion: None,
            id_tail: 174,
            address: "某市某区示例路 174 号",
        },
        after: SeedAfter::Rehired("2023-06-30", "2025-09-01", "行政部"),
    },
    // 登记时名字敲错了一条，已作废（勾选"显示已作废的档案"才看得到；撤销作废的示例用它）
    ExtraSeed {
        seed: Seed {
            no: "E2024013",
            name: "何二二二",
            department: "风控部",
            post: "专员",
            grade: "R1",
            category: "staff",
            joined: "2024-10-14",
            contract: SeedContract::NotRecorded,
            gender: "male",
            birth: "2002-03-27",
            work_start: "2024-07",
            system_start: "2024-10",
            native_place: "江苏徐州",
            political_status: "masses",
            education: ("bachelor", "bachelor", "示例学院", "审计学"),
            qualification: None,
            promotion: None,
            id_tail: 106,
            address: "某市某区示例路 104 号",
        },
        after: SeedAfter::Voided,
    },
    // 临近退休、办了弹性提前：1967 年 3 月出生的男职工，现行法定退休日期是 2027-10-15（60 岁 7 个月），
    // 改革前的法定退休日期是 2027-03-15，计划提前到这一天（弹性提前最早到这里）
    ExtraSeed {
        seed: Seed {
            no: "E1998003",
            name: "罗九九",
            department: "投资部",
            post: "主管",
            grade: "R5",
            category: "staff",
            joined: "1998-07-01",
            contract: SeedContract::OpenEnded,
            gender: "male",
            birth: "1967-03-15",
            work_start: "1990-07",
            system_start: "1998-07",
            native_place: "江苏无锡",
            political_status: "masses",
            education: ("bachelor", "bachelor", "示例大学", "经济学"),
            qualification: None,
            promotion: None,
            id_tail: 130,
            address: "某市某区示例路 130 号",
        },
        after: SeedAfter::RetirementPlan(
            "male",
            "2027-03-15",
            "2026-12-10",
            "本人提出弹性提前，已和本人确认",
        ),
    },
    // ---- 2026-12-21 按使用者要求补的一批：1970–1980 年出生、临近退休的人，给退休功能做测试（全部编造）。
    // 日期都按现行政策（2025 年 1 月起渐进式延迟）算，测试里核对过 ----
    // 男职工，1971 年 3 月出生：现行法定退休日期 2032-10-19（61 岁 7 个月），计划弹性延迟一年
    ExtraSeed {
        seed: Seed {
            no: "E2008012",
            name: "褚十二",
            department: "财务部",
            post: "主管",
            grade: "R5",
            category: "staff",
            joined: "2008-09-01",
            contract: SeedContract::OpenEnded,
            gender: "male",
            birth: "1971-03-19",
            work_start: "1993-07",
            system_start: "2008-09",
            native_place: "江苏南通",
            political_status: "party_member",
            education: ("college", "", "示例职业学院", "会计学"),
            qualification: Some(("title", "初级会计师", "assistant", "1998-12")),
            promotion: None,
            id_tail: 152,
            address: "某市某区示例路 152 号",
        },
        after: SeedAfter::RetirementPlan(
            "male",
            "2033-10-19",
            "2026-11-20",
            "本人愿意多干一年，已和本人确认",
        ),
    },
    // 男职工，1972 年 9 月出生：现行法定退休日期 2034-09-26（62 周岁），计划就按法定日期
    ExtraSeed {
        seed: Seed {
            no: "E2010016",
            name: "卫十三",
            department: "行政部",
            post: "主管",
            grade: "R5",
            category: "staff",
            joined: "2010-07-01",
            contract: SeedContract::OpenEnded,
            gender: "male",
            birth: "1972-09-26",
            work_start: "1994-07",
            system_start: "2010-07",
            native_place: "江苏镇江",
            political_status: "party_member",
            education: ("college", "", "示例职业学院", "档案管理"),
            qualification: Some(("title", "中级档案管理员", "intermediate", "2019-10")),
            promotion: None,
            id_tail: 154,
            address: "某市某区示例路 154 号",
        },
        after: SeedAfter::RetirementPlan(
            "male",
            "2034-09-26",
            "2026-12-01",
            "按法定年龄退休，已和本人确认",
        ),
    },
    // 原 55 岁退休的女职工，1971 年 10 月出生：现行法定退休日期 2027-04-14（55 岁 6 个月），类别明确设置、没设计划
    ExtraSeed {
        seed: Seed {
            no: "E2006011",
            name: "朱十七",
            department: "财务部",
            post: "主管",
            grade: "R5",
            category: "staff",
            joined: "2006-08-01",
            contract: SeedContract::OpenEnded,
            gender: "female",
            birth: "1971-10-14",
            work_start: "1993-07",
            system_start: "2006-08",
            native_place: "江苏无锡",
            political_status: "party_member",
            education: ("college", "", "示例职业学院", "会计学"),
            qualification: Some(("title", "中级会计师", "intermediate", "2005-11")),
            promotion: None,
            id_tail: 156,
            address: "某市某区示例路 156 号",
        },
        after: SeedAfter::RetirementCategory("female_55"),
    },
    // 原 55 岁退休的女职工，1972 年 4 月出生：现行法定退休日期 2027-11-22（55 岁 7 个月）
    ExtraSeed {
        seed: Seed {
            no: "E2013024",
            name: "秦十八",
            department: "风控部",
            post: "部门经理",
            grade: "R7",
            category: "middle",
            joined: "2013-04-08",
            contract: SeedContract::OpenEnded,
            gender: "female",
            birth: "1972-04-22",
            work_start: "1996-07",
            system_start: "2013-04",
            native_place: "江苏常州",
            political_status: "party_member",
            education: ("master", "master", "示例大学", "法学"),
            qualification: Some(("certificate", "法律职业资格证书", "intermediate", "2003-09")),
            promotion: Some(("2020-10-01", "主管")),
            id_tail: 160,
            address: "某市某区示例路 160 号",
        },
        after: SeedAfter::RetirementCategory("female_55"),
    },
    // 原 55 岁退休的女职工，1973 年 8 月出生：现行法定退休日期 2029-07-01（55 岁 11 个月），
    // 计划弹性提前到改革前的法定退休日期 2028-08-01（最早能到这里）
    ExtraSeed {
        seed: Seed {
            no: "E2009020",
            name: "尤十九",
            department: "行政部",
            post: "主管",
            grade: "R5",
            category: "staff",
            joined: "2009-12-01",
            contract: SeedContract::OpenEnded,
            gender: "female",
            birth: "1973-08-01",
            work_start: "1995-07",
            system_start: "2009-12",
            native_place: "江苏扬州",
            political_status: "masses",
            education: ("college", "", "示例职业学院", "行政管理"),
            qualification: None,
            promotion: None,
            id_tail: 162,
            address: "某市某区示例路 162 号",
        },
        after: SeedAfter::RetirementPlan(
            "female_55",
            "2028-08-01",
            "2026-12-08",
            "本人提出按改革前的年龄弹性提前，已和本人确认",
        ),
    },
    // 原 55 岁退休的女职工，1978 年 5 月出生：现行法定退休日期 2035-07-23（57 岁 2 个月）
    ExtraSeed {
        seed: Seed {
            no: "E2017019",
            name: "施二十",
            department: "投资部",
            post: "专员",
            grade: "R3",
            category: "staff",
            joined: "2017-06-12",
            contract: SeedContract::OpenEnded,
            gender: "female",
            birth: "1978-05-23",
            work_start: "2000-07",
            system_start: "2017-06",
            native_place: "江苏泰州",
            political_status: "masses",
            education: ("bachelor", "bachelor", "示例学院", "投资学"),
            qualification: None,
            promotion: None,
            id_tail: 164,
            address: "某市某区示例路 164 号",
        },
        after: SeedAfter::RetirementCategory("female_55"),
    },
    // 原 50 岁退休的女职工，1976 年 7 月出生：现行法定退休日期 2027-05-09（50 岁 10 个月），离得最近
    ExtraSeed {
        seed: Seed {
            no: "E2015014",
            name: "孔二十一",
            department: "行政部",
            post: "专员",
            grade: "R3",
            category: "staff",
            joined: "2015-03-02",
            contract: SeedContract::OpenEnded,
            gender: "female",
            birth: "1976-07-09",
            work_start: "1998-07",
            system_start: "2015-03",
            native_place: "江苏南京",
            political_status: "masses",
            education: ("college", "", "示例职业学院", "文秘"),
            qualification: None,
            promotion: None,
            id_tail: 166,
            address: "某市某区示例路 166 号",
        },
        after: SeedAfter::RetirementCategory("female_50"),
    },
    // 原 50 岁退休的女职工，1976 年 12 月出生：现行法定退休日期 2027-12-18（51 周岁）
    ExtraSeed {
        seed: Seed {
            no: "E2018022",
            name: "严二十二",
            department: "财务部",
            post: "助理",
            grade: "R2",
            category: "staff",
            joined: "2018-08-06",
            contract: SeedContract::Fixed("2028-08-05"),
            gender: "female",
            birth: "1976-12-18",
            work_start: "1996-07",
            system_start: "2018-08",
            native_place: "江苏无锡",
            political_status: "masses",
            education: ("college", "", "示例职业学院", "会计电算化"),
            qualification: None,
            promotion: None,
            id_tail: 168,
            address: "某市某区示例路 168 号",
        },
        after: SeedAfter::RetirementCategory("female_50"),
    },
    // 原 50 岁退休的女职工，1976 年 3 月出生：现行法定退休日期 2026-11-21，已经过了、人还在岗（到了年龄还没办）
    ExtraSeed {
        seed: Seed {
            no: "E2014026",
            name: "华二十三",
            department: "人力资源部",
            post: "专员",
            grade: "R3",
            category: "staff",
            joined: "2014-09-15",
            contract: SeedContract::OpenEnded,
            gender: "female",
            birth: "1976-03-21",
            work_start: "1998-07",
            system_start: "2014-09",
            native_place: "江苏南通",
            political_status: "party_member",
            education: ("college", "", "示例职业学院", "人力资源管理"),
            qualification: None,
            promotion: None,
            id_tail: 170,
            address: "某市某区示例路 170 号",
        },
        after: SeedAfter::RetirementCategory("female_50"),
    },
    // 原 50 岁退休的女职工，1980 年 10 月出生：现行法定退休日期 2033-09-08（52 岁 11 个月）
    ExtraSeed {
        seed: Seed {
            no: "E2020027",
            name: "金二十四",
            department: "风控部",
            post: "专员",
            grade: "R3",
            category: "staff",
            joined: "2020-06-01",
            contract: SeedContract::Fixed("2027-05-31"),
            gender: "female",
            birth: "1980-10-08",
            work_start: "2002-07",
            system_start: "2020-06",
            native_place: "江苏徐州",
            political_status: "league_member",
            education: ("bachelor", "bachelor", "示例学院", "审计学"),
            qualification: None,
            promotion: None,
            id_tail: 172,
            address: "某市某区示例路 172 号",
        },
        after: SeedAfter::RetirementCategory("female_50"),
    },
    // 办了内退的男职工，1970 年 6 月出生，2024 年 6 月起内退：现行法定退休日期 2031-11-15（61 岁 5 个月）
    ExtraSeed {
        seed: Seed {
            no: "E1996002",
            name: "陶二十六",
            department: "投资部",
            post: "主管",
            grade: "R5",
            category: "staff",
            joined: "1996-07-01",
            contract: SeedContract::OpenEnded,
            gender: "male",
            birth: "1970-06-15",
            work_start: "1992-07",
            system_start: "1996-07",
            native_place: "江苏南京",
            political_status: "party_member",
            education: ("bachelor", "bachelor", "示例大学", "经济学"),
            qualification: None,
            promotion: None,
            id_tail: 174,
            address: "某市某区示例路 174 号",
        },
        after: SeedAfter::EarlyRetired("2024-06-01", None),
    },
    // 办了内退的女职工，1977 年 6 月出生，2025 年 7 月起内退：按原 50 岁一类算，现行法定退休日期 2028-09-11（51 岁 3 个月）
    ExtraSeed {
        seed: Seed {
            no: "E2002018",
            name: "姜二十七",
            department: "行政部",
            post: "专员",
            grade: "R3",
            category: "staff",
            joined: "2002-11-04",
            contract: SeedContract::OpenEnded,
            gender: "female",
            birth: "1977-06-11",
            work_start: "1999-07",
            system_start: "2002-11",
            native_place: "江苏盐城",
            political_status: "masses",
            education: ("college", "", "示例职业学院", "行政管理"),
            qualification: None,
            promotion: None,
            id_tail: 176,
            address: "某市某区示例路 176 号",
        },
        after: SeedAfter::EarlyRetired("2025-07-01", Some("female_50")),
    },
    // 二期工资示例（交付分册 3.3）：上月 1 日起待岗的人。固定月金额、编辑中的月份实发为负的那一行
    ExtraSeed {
        seed: Seed {
            no: "E2020031",
            name: "戚二十八",
            department: "投资部",
            post: "专员",
            grade: "R3",
            category: "staff",
            joined: "2020-09-07",
            contract: SeedContract::Fixed("2028-09-06"),
            gender: "male",
            birth: "1982-10-19",
            work_start: "2004-07",
            system_start: "2020-09",
            native_place: "江苏常州",
            political_status: "masses",
            education: ("bachelor", "", "示例学院", "投资学"),
            qualification: None,
            promotion: None,
            id_tail: 178,
            address: "某市某区示例路 178 号",
        },
        after: SeedAfter::StandbyFromLastMonth,
    },
    // 二期工资示例：本月 15 日辞职的人。仍在当月名单里、按在职计薪天数折算
    ExtraSeed {
        seed: Seed {
            no: "E2022032",
            name: "谢二十九",
            department: "行政部",
            post: "专员",
            grade: "R3",
            category: "staff",
            joined: "2022-05-16",
            contract: SeedContract::Fixed("2027-05-15"),
            gender: "female",
            birth: "1995-03-08",
            work_start: "2017-07",
            system_start: "2022-05",
            native_place: "江苏淮安",
            political_status: "league_member",
            education: ("bachelor", "bachelor", "示例学院", "行政管理"),
            qualification: None,
            promotion: None,
            id_tail: 180,
            address: "某市某区示例路 180 号",
        },
        after: SeedAfter::LeavesThisMonth,
    },
    // 二期工资示例：本月 10 日入职的人。月中入职、首月折算，没有期初累计数；
    // 工号跟着入职年份走（一期"入职年份 + 流水号"的规则），补缺的月份不同工号就不同
    ExtraSeed {
        seed: Seed {
            // 占位：真正的工号在 fill 里按入职年份生成（E…0033）
            no: "E0000033",
            name: "邹三十",
            department: "财务部",
            post: "助理",
            grade: "R2",
            category: "staff",
            joined: "2026-01-01",
            contract: SeedContract::Fixed("2029-12-31"),
            gender: "male",
            birth: "1999-11-02",
            work_start: "2026-01",
            system_start: "2026-01",
            native_place: "江苏宿迁",
            political_status: "masses",
            education: ("bachelor", "bachelor", "示例学院", "会计学"),
            qualification: None,
            promotion: None,
            id_tail: 182,
            address: "某市某区示例路 182 号",
        },
        after: SeedAfter::JoinsThisMonth,
    },
];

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
    // ---- 2026-12-21 补的：1970–1980 年出生、没什么特殊经历的人（全部编造） ----
    // 男职工，1970 年 1 月出生：现行法定退休日期 2031-05-08（61 岁 4 个月）
    Seed {
        no: "E2005005",
        name: "冯十一",
        department: "风控部",
        post: "部门经理",
        grade: "R7",
        category: "middle",
        joined: "2005-03-01",
        contract: SeedContract::OpenEnded,
        gender: "male",
        birth: "1970-01-08",
        work_start: "1992-07",
        system_start: "2005-03",
        native_place: "江苏南京",
        political_status: "party_member",
        education: ("bachelor", "bachelor", "示例大学", "金融学"),
        qualification: Some(("title", "高级经济师", "senior", "2015-12")),
        promotion: Some(("2013-04-01", "主管")),
        id_tail: 151,
        address: "某市某区示例路 151 号",
    },
    // 男职工，1974 年 10 月出生：现行法定退休日期 2037-04-05（62 岁 6 个月）
    Seed {
        no: "E2012021",
        name: "蒋十四",
        department: "总经办",
        post: "部门经理",
        grade: "R9",
        category: "executive",
        joined: "2012-05-14",
        contract: SeedContract::OpenEnded,
        gender: "male",
        birth: "1974-10-05",
        work_start: "1996-07",
        system_start: "2012-05",
        native_place: "江苏苏州",
        political_status: "party_member",
        education: ("master", "master", "示例大学", "工商管理"),
        qualification: Some(("title", "高级会计师", "senior", "2018-11")),
        promotion: Some(("2019-01-01", "主管")),
        id_tail: 153,
        address: "某市某区示例路 153 号",
    },
    // 男职工，1976 年 8 月出生：现行法定退休日期 2039-07-30（62 岁 11 个月，差一个月到封顶的 63 岁）
    Seed {
        no: "E2016018",
        name: "韩十五",
        department: "人力资源部",
        post: "专员",
        grade: "R4",
        category: "staff",
        joined: "2016-11-07",
        contract: SeedContract::OpenEnded,
        gender: "male",
        birth: "1976-08-30",
        work_start: "1998-07",
        system_start: "2016-11",
        native_place: "江苏徐州",
        political_status: "masses",
        education: ("college", "", "示例职业学院", "人力资源管理"),
        qualification: None,
        promotion: None,
        id_tail: 155,
        address: "某市某区示例路 155 号",
    },
    // 男职工，1980 年 2 月出生：延迟到封顶，63 周岁，现行法定退休日期 2043-02-14
    Seed {
        no: "E2019033",
        name: "杨十六",
        department: "行政部",
        post: "部门经理",
        grade: "R7",
        category: "middle",
        joined: "2019-10-21",
        contract: SeedContract::Fixed("2028-10-20"),
        gender: "male",
        birth: "1980-02-14",
        work_start: "2002-07",
        system_start: "2019-10",
        native_place: "江苏盐城",
        political_status: "party_member",
        education: ("bachelor", "bachelor", "示例学院", "行政管理"),
        qualification: None,
        promotion: Some(("2023-07-01", "主管")),
        id_tail: 157,
        address: "某市某区示例路 157 号",
    },
    // 女职工，1979 年 2 月出生，没有设置退休年龄类别：系统按退休最早的一类（原 50 岁）估算，
    // 2031-03-06（52 岁 1 个月），并提醒核对
    Seed {
        no: "E2011031",
        name: "魏二十五",
        department: "投资部",
        post: "主管",
        grade: "R5",
        category: "staff",
        joined: "2011-03-15",
        contract: SeedContract::OpenEnded,
        gender: "female",
        birth: "1979-02-06",
        work_start: "2001-07",
        system_start: "2011-03",
        native_place: "江苏淮安",
        political_status: "masses",
        education: ("bachelor", "bachelor", "示例大学", "经济学"),
        qualification: Some((
            "certificate",
            "企业人力资源管理师",
            "intermediate",
            "2016-10",
        )),
        promotion: None,
        id_tail: 158,
        address: "某市某区示例路 158 号",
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

/// 全部示例员工：普通的人，加上入职后另有经历的人。
fn everyone() -> impl Iterator<Item = (&'static Seed, Option<&'static SeedAfter>)> {
    SEEDS
        .iter()
        .map(|seed| (seed, None))
        .chain(EXTRAS.iter().map(|extra| (&extra.seed, Some(&extra.after))))
}

/// 一个示例员工按入职后的经历该有的在岗状态。
fn status_of(after: Option<&SeedAfter>) -> &'static str {
    match after {
        Some(SeedAfter::Retired(_)) => codes::status::RETIRED,
        Some(SeedAfter::Left(_)) => codes::status::LEFT,
        Some(SeedAfter::EarlyRetired(..)) => codes::status::EARLY_RETIRED,
        // 二期工资示例：待岗是档案上的在岗状态；本月离职的档案状态是离职；月中入职的在岗
        Some(SeedAfter::StandbyFromLastMonth) => codes::status::STANDBY,
        Some(SeedAfter::LeavesThisMonth) => codes::status::LEFT,
        Some(SeedAfter::JoinsThisMonth) => codes::status::ON_DUTY,
        _ => codes::status::ON_DUTY,
    }
}

/// 档案上明确设置的退休年龄类别；没设置时是 `None`（女职工这时由系统按退休最早的一类估算）。
fn category_of(after: Option<&SeedAfter>) -> Option<&'static str> {
    match after {
        Some(SeedAfter::RetirementPlan(category, ..))
        | Some(SeedAfter::RetirementCategory(category)) => Some(*category),
        Some(SeedAfter::EarlyRetired(_, category)) => *category,
        _ => None,
    }
}

/// 示例员工里状态是"在岗"的人数：不算退休、离职、内退和已作废的。
pub fn employee_count() -> usize {
    everyone()
        .filter(|(_, after)| status_of(*after) == codes::status::ON_DUTY)
        .count()
}

/// 示例员工里没作废的人数：员工档案列表不加任何条件时列出的行数。
pub fn listed_count() -> usize {
    everyone()
        .filter(|(_, after)| !matches!(after, Some(SeedAfter::Voided)))
        .count()
}

/// 按工号找到一个示例员工的姓名（测试断言用）。
pub fn name_of(no: &str) -> Option<&'static str> {
    everyone()
        .find(|(seed, after)| match after {
            // 月中入职的示例员工工号跟着入职年份走（`E` + 年份 + `0033`），按结尾认
            Some(SeedAfter::JoinsThisMonth) => {
                no.len() == 9 && no.starts_with('E') && no.ends_with("0033")
            }
            _ => seed.no == no,
        })
        .map(|(seed, _)| seed.name)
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

/// 给示例员工补的一条变动履历。
struct ChangeSeed {
    kind: &'static str,
    date: Date,
    before: ChangeFields,
    after: ChangeFields,
    before_ref: ChangeRef,
    after_ref: ChangeRef,
}

/// 给示例员工补一条离职记录。
fn add_departure(
    tx: &rusqlite::Transaction<'_>,
    employee_id: EmployeeId,
    leave_date: Date,
    reason: &str,
    at: &str,
    by: &str,
) -> Result<(), StorageError> {
    let mut record = Departure {
        id: RecordId(0),
        employee_id,
        leave_date,
        reason: reason.to_string(),
        severance_note: String::new(),
        severance_amount_cents: None,
        voided: false,
    };
    repo::records::insert_departure(tx, &mut record, at, by)
}

/// 给示例员工补一条变动履历（带编号快照，演示版里可以撤销）。返回记录的编号。
fn add_change(
    tx: &rusqlite::Transaction<'_>,
    employee_id: EmployeeId,
    seed: ChangeSeed,
    at: &str,
    by: &str,
) -> Result<RecordId, StorageError> {
    let mut change = EmploymentChange {
        id: RecordId(0),
        employee_id,
        change_type: seed.kind.to_string(),
        effective_date: seed.date,
        before: seed.before,
        after: seed.after,
        before_ref: Some(seed.before_ref),
        after_ref: Some(seed.after_ref),
        reason: String::new(),
        operator: by.to_string(),
        created_at: String::new(),
        voided: false,
        voided_at: String::new(),
        voided_by: String::new(),
        void_reason: String::new(),
    };
    repo::records::insert_change(tx, &mut change, at)?;
    Ok(change.id)
}

/// 往一个空库里写入全部示例数据：先预置字典，再建单位、部门、职务、职级，最后登记员工和各自的明细。
pub fn populate(storage: &mut Storage, at: &str, by: &str) -> Result<(), StorageError> {
    fill(storage, at, by, false).map(|_| ())
}

/// 给已有的库补示例数据（[`populate`] 的"只加缺的"）：只加工号还不在库里的示例员工，库里已有的人、
/// 照片、设置一律不动；示例要用的退休参数只在还没设置时填上。单位、部门、职务、职级用库里现成的
/// （编码 `HQ` 的单位），每一样都得在职，缺了哪一样就什么都不写；库里还没有单位的空库则连组织结构一起建。
/// **调用方负责先备份。**
pub fn top_up(storage: &mut Storage, at: &str, by: &str) -> Result<TopUp, StorageError> {
    fill(storage, at, by, true)
}

/// 补示例数据的结果：补了谁、填了哪些参数（给调用方打印、记日志用）。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TopUp {
    /// 补进去的示例员工的姓名，按示例的顺序。
    pub added: Vec<&'static str>,
    /// 库里原来没有、这次填上的示例参数（工资规则 + 社保的九个键）。
    pub filled_parameters: Vec<&'static str>,
    /// 这次补上的工资示例的月份（"YYYY-MM 已封账""YYYY-MM 编辑中"；补缺幂等、两次都在时是空）。
    pub payroll: Vec<String>,
    /// 跳过工资示例的原因（库里已经有别的工资月份）；补上了工资示例时是空。
    pub payroll_skipped: Option<String>,
    /// 这次启用了社保公积金自动计算（S10：只在补出了演示月份时发生——先启用再建月份；
    /// 库里已经启用过、或这次没有建演示月份时是假）。
    pub social_auto_enabled: bool,
    /// 没有启用自动计算的说明（库里已经有工资月份时给一句带去路的话；其余情况是空）。
    pub social_note: Option<String>,
}

/// 示例数据要用的退休参数：法定退休年龄表按现行政策填好（系统默认是空的，由使用者点
/// 「按现行政策填入」后确认），提前 365、180、90 天提醒。
fn sample_retirement_parameters() -> Vec<(&'static str, String)> {
    vec![
        (
            "retirement.age_table",
            retirement_rules_json(&retirement::current_policy_rules()),
        ),
        ("reminder.retirement_days", "365,180,90".to_string()),
    ]
}

/// 示例员工要挂的单位、部门、职务、职级的编号：新库是刚插入的，补已有的库时按名称取库里现成的。
struct Org {
    unit_id: UnitId,
    /// （名称, 编号）。
    departments: Vec<(String, DepartmentId)>,
    positions: Vec<(String, PositionId)>,
    /// （编码, 编号）。
    grades: Vec<(String, JobGradeId)>,
}

impl Org {
    /// 在空库里建示例的单位、部门、职务、职级。
    fn create(tx: &rusqlite::Transaction<'_>, at: &str, by: &str) -> Result<Org, StorageError> {
        let mut company = Unit {
            id: UnitId(0),
            code: "HQ".to_string(),
            name: COMPANY_NAME.to_string(),
            short_name: COMPANY_SHORT_NAME.to_string(),
            sort_order: 0,
            status: ItemStatus::Active,
        };
        repo::org::insert_unit(tx, &mut company, at, by)?;
        let unit_id = company.id;

        let mut departments = Vec::new();
        for (order, (code, name)) in DEPARTMENTS.iter().enumerate() {
            let mut department = Department {
                id: DepartmentId(0),
                unit_id,
                parent_id: None,
                code: (*code).to_string(),
                name: (*name).to_string(),
                sort_order: order as u32,
                status: ItemStatus::Active,
            };
            repo::org::insert_department(tx, &mut department, at, by)?;
            departments.push(((*name).to_string(), department.id));
        }

        let mut positions = Vec::new();
        for (order, (code, name)) in POSITIONS.iter().enumerate() {
            let mut position = Position {
                id: PositionId(0),
                code: (*code).to_string(),
                name: (*name).to_string(),
                sort_order: order as u32,
                status: ItemStatus::Active,
            };
            repo::org::insert_position(tx, &mut position, at, by)?;
            positions.push(((*name).to_string(), position.id));
        }

        // 职级 R1 到 R11；R7 是管理通道，其余是通用职级
        let mut grades = Vec::new();
        for level in 1..=11 {
            let mut grade = JobGrade {
                id: JobGradeId(0),
                code: format!("R{level}"),
                name: format!("R{level}"),
                track: (level == 7).then(|| codes::job_track::MANAGEMENT.to_string()),
                sort_order: level,
                status: ItemStatus::Active,
            };
            repo::org::insert_job_grade(tx, &mut grade, at, by)?;
            grades.push((grade.code.clone(), grade.id));
        }
        Ok(Org {
            unit_id,
            departments,
            positions,
            grades,
        })
    }

    /// 用库里现成的：演示版、测试用的库本来就是示例数据建的，名称都对得上。
    /// 示例要用的每一样都得是在职的，缺了就报错（这时一个事务里什么都还没写）。
    fn from_library(
        tx: &rusqlite::Transaction<'_>,
        at: &str,
        by: &str,
    ) -> Result<Org, StorageError> {
        let units = repo::org::units(tx)?;
        // 还没有单位的空库：组织结构整个建一遍。已经有别的单位的库和示例数据对不上，不补
        let Some(unit) = units
            .iter()
            .find(|unit| unit.code == "HQ" && unit.status == ItemStatus::Active)
        else {
            return if units.is_empty() {
                Org::create(tx, at, by)
            } else {
                Err(StorageError::Invalid(
                    "库里已经有别的单位，和示例数据对不上，补不了".to_string(),
                ))
            };
        };
        let unit_id = unit.id;
        let departments = repo::org::departments(tx, Some(unit_id))?
            .into_iter()
            .filter(|department| department.status == ItemStatus::Active)
            .map(|department| (department.name, department.id))
            .collect::<Vec<_>>();
        let positions = repo::org::positions(tx)?
            .into_iter()
            .filter(|position| position.status == ItemStatus::Active)
            .map(|position| (position.name, position.id))
            .collect::<Vec<_>>();
        let grades = repo::org::job_grades(tx)?
            .into_iter()
            .filter(|grade| grade.status == ItemStatus::Active)
            .map(|grade| (grade.code, grade.id))
            .collect::<Vec<_>>();
        let org = Org {
            unit_id,
            departments,
            positions,
            grades,
        };
        for (_, name) in DEPARTMENTS {
            org.ensure(&org.departments, name, "部门")?;
        }
        for (_, name) in POSITIONS {
            org.ensure(&org.positions, name, "职务")?;
        }
        for level in 1..=11 {
            org.ensure(&org.grades, &format!("R{level}"), "职级")?;
        }
        Ok(org)
    }

    fn ensure<T>(&self, items: &[(String, T)], key: &str, what: &str) -> Result<(), StorageError> {
        if items.iter().any(|(found, _)| found == key) {
            return Ok(());
        }
        Err(StorageError::Invalid(format!(
            "库里没有在职的{what}「{key}」，补不了示例数据"
        )))
    }

    fn lookup<T: Copy>(&self, items: &[(String, T)], key: &str, what: &str) -> T {
        items
            .iter()
            .find(|(found, _)| found == key)
            .map(|(_, id)| *id)
            .unwrap_or_else(|| panic!("示例数据的{what}都在：{key}"))
    }

    fn department(&self, name: &str) -> DepartmentId {
        self.lookup(&self.departments, name, "部门")
    }

    fn position(&self, name: &str) -> PositionId {
        self.lookup(&self.positions, name, "职务")
    }

    fn grade(&self, code: &str) -> JobGradeId {
        self.lookup(&self.grades, code, "职级")
    }
}

/// `only_missing` 为假时往空库里写全部示例数据；为真时只补库里没有的（见 [`top_up`]）。
fn fill(
    storage: &mut Storage,
    at: &str,
    by: &str,
    only_missing: bool,
) -> Result<TopUp, StorageError> {
    if !only_missing {
        crate::seed::apply(storage, at, by)?;
    }
    let tx = storage.transaction()?;

    let org = if only_missing {
        Org::from_library(&tx, at, by)?
    } else {
        Org::create(&tx, at, by)?
    };
    // 补已有的库时，工号已经被占用（包括已作废的）的示例员工不再登记
    let taken: Vec<String> = if only_missing {
        repo::employee::employees(
            &tx,
            &EmployeeQuery {
                include_voided: true,
                ..EmployeeQuery::default()
            },
        )?
        .into_iter()
        .map(|employee| employee.input.employee_no)
        .collect()
    } else {
        Vec::new()
    };

    // 二期工资示例（WP39）的月份跟着传入的时间走（交付分册 3.1）：编辑中的月份是 `at` 所在的月
    let this_month = pay::demo_month_of(at)?;
    let mut added = Vec::new();
    for (seed, after) in everyone() {
        // 工号跟入职年份走的那个示例员工（月中入职）在这里算（见 `pay::seed_identity`）
        let (employee_no, joined) = pay::seed_identity(seed, after, this_month);
        if taken.contains(&employee_no) {
            continue;
        }
        let joined_year = joined.year();
        // 复职的人：进入本公司时间是复职的日期，部门是复职后的部门；最初入职的日期单独记着
        let rehired = match after {
            Some(SeedAfter::Rehired(_, again, department)) => Some((day(again), *department)),
            _ => None,
        };
        let company_entry_date = rehired.map_or(joined, |(again, _)| again);
        let status = status_of(after);
        // 办了弹性提前的人：退休年龄类别和计划退休日期记在档案上
        let plan = match after {
            Some(SeedAfter::RetirementPlan(category, planned, confirmed, note)) => {
                Some((*category, day(planned), day(confirmed), *note))
            }
            _ => None,
        };
        let mut employee = Employee::new(EmployeeInput {
            employee_no,
            unit_id: Some(org.unit_id),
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
            first_entry_date: Some(joined),
            company_entry_date: Some(company_entry_date),
            department_id: Some(rehired.map_or_else(
                || org.department(seed.department),
                |(_, department)| org.department(department),
            )),
            position_id: Some(org.position(seed.post)),
            job_grade_id: Some(org.grade(seed.grade)),
            category_code: Some(seed.category.to_string()),
            employment_status: status.to_string(),
            address: seed.address.to_string(),
            emergency_contact_name: "李某某".to_string(),
            emergency_contact_relationship: Some("spouse".to_string()),
            emergency_contact_phone: format!("138{:08}", seed.id_tail),
            remark: String::new(),
            retirement_category: category_of(after).map(str::to_string),
            planned_retire_date: plan.map(|(_, planned, _, _)| planned),
            retire_plan_confirmed_on: plan.map(|(_, _, confirmed, _)| confirmed),
            retire_plan_note: plan.map_or_else(String::new, |(_, _, _, note)| note.to_string()),
        });
        repo::employee::insert_employee(&tx, &mut employee, at, by)?;
        let id = employee.id;
        added.push(seed.name);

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
                start_date: company_entry_date,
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
            before_ref: None,
            after_ref: None,
            reason: String::new(),
            operator: by.to_string(),
            created_at: String::new(),
            voided: false,
            voided_at: String::new(),
            voided_by: String::new(),
            void_reason: String::new(),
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
                before_ref: None,
                after_ref: None,
                reason: "工作需要".to_string(),
                operator: by.to_string(),
                created_at: String::new(),
                voided: false,
                voided_at: String::new(),
                voided_by: String::new(),
                void_reason: String::new(),
            };
            repo::records::insert_change(&tx, &mut change, at)?;
        }

        // 入职之后的经历（退休、离职、复职、已作废）。这几条履历带编号快照，演示版里可以撤销。
        let position_ref = employee.input.position_id.map(|found| found.0);
        let grade_ref = employee.input.job_grade_id.map(|found| found.0);
        let category_ref = employee.input.category_code.clone();
        let snapshot = |status: &str, department: Option<DepartmentId>, entry: Date| ChangeRef {
            department_id: department.map(|found| found.0),
            position_id: position_ref,
            job_grade_id: grade_ref,
            category_code: category_ref.clone(),
            employment_status: status.to_string(),
            company_entry_date: Some(hr_domain::dates::format_day(entry)),
        };
        let first_department = org.department(seed.department);
        let fields = |status: &str, department: Option<DepartmentId>| ChangeFields {
            department: department.map(|_| seed.department.to_string()),
            employment_status: Some(status.to_string()),
            company_entry_date: Some(hr_domain::dates::format_day(joined)),
            ..ChangeFields::default()
        };
        match after {
            None => {}
            Some(SeedAfter::Voided) => {
                repo::employee::void_employee(&tx, id, at, by)?;
            }
            Some(SeedAfter::Retired(date)) => {
                // 退休前有一次办错的待岗，当天发现、撤销了
                let wrong = day("2025-11-03");
                let standby = add_change(
                    &tx,
                    id,
                    ChangeSeed {
                        kind: codes::change_type::STANDBY,
                        date: wrong,
                        before: fields("在岗", Some(first_department)),
                        after: fields("待岗", Some(first_department)),
                        before_ref: snapshot(
                            codes::status::ON_DUTY,
                            Some(first_department),
                            joined,
                        ),
                        after_ref: snapshot(codes::status::STANDBY, Some(first_department), joined),
                    },
                    at,
                    by,
                )?;
                repo::records::void_change(
                    &tx,
                    standby,
                    "办错了：把别人办成了待岗，当天发现",
                    at,
                    by,
                )?;
                let date = day(date);
                add_departure(&tx, id, date, codes::departure_reason::RETIRE, at, by)?;
                add_change(
                    &tx,
                    id,
                    ChangeSeed {
                        kind: codes::change_type::RETIRE,
                        date,
                        before: fields("在岗", Some(first_department)),
                        after: fields("退休", Some(first_department)),
                        before_ref: snapshot(
                            codes::status::ON_DUTY,
                            Some(first_department),
                            joined,
                        ),
                        after_ref: snapshot(codes::status::RETIRED, Some(first_department), joined),
                    },
                    at,
                    by,
                )?;
            }
            Some(SeedAfter::Left(date)) => {
                let date = day(date);
                add_departure(&tx, id, date, "resign", at, by)?;
                add_change(
                    &tx,
                    id,
                    ChangeSeed {
                        kind: codes::change_type::LEAVE,
                        date,
                        before: fields("在岗", Some(first_department)),
                        after: fields("离职", Some(first_department)),
                        before_ref: snapshot(
                            codes::status::ON_DUTY,
                            Some(first_department),
                            joined,
                        ),
                        after_ref: snapshot(codes::status::LEFT, Some(first_department), joined),
                    },
                    at,
                    by,
                )?;
            }
            Some(SeedAfter::Rehired(left, again, _)) => {
                let (left, again) = (day(left), day(again));
                let now_department = employee.input.department_id;
                add_departure(&tx, id, left, "resign", at, by)?;
                add_change(
                    &tx,
                    id,
                    ChangeSeed {
                        kind: codes::change_type::LEAVE,
                        date: left,
                        before: fields("在岗", Some(first_department)),
                        after: fields("离职", Some(first_department)),
                        before_ref: snapshot(
                            codes::status::ON_DUTY,
                            Some(first_department),
                            joined,
                        ),
                        after_ref: snapshot(codes::status::LEFT, Some(first_department), joined),
                    },
                    at,
                    by,
                )?;
                add_change(
                    &tx,
                    id,
                    ChangeSeed {
                        kind: codes::change_type::REHIRE,
                        date: again,
                        before: ChangeFields {
                            company_entry_date: Some(hr_domain::dates::format_day(joined)),
                            ..fields("离职", Some(first_department))
                        },
                        after: ChangeFields {
                            company_entry_date: Some(hr_domain::dates::format_day(again)),
                            ..fields("在岗", now_department)
                        },
                        before_ref: snapshot(codes::status::LEFT, Some(first_department), joined),
                        after_ref: snapshot(codes::status::ON_DUTY, now_department, again),
                    },
                    at,
                    by,
                )?;
            }
            // 退休计划、退休年龄类别记在档案上，不产生履历
            Some(SeedAfter::RetirementPlan(..)) | Some(SeedAfter::RetirementCategory(_)) => {}
            Some(SeedAfter::EarlyRetired(since, _)) => {
                // 内退：状态是内退，留一条带编号快照的履历（演示版里可以撤销）和一条内退记录。
                // 税前生活费只在新建示例库时填上（工资示例用它自动生成薪酬标准）；
                // 补已有的库时不改已有的内退记录（交付分册 3.4）
                let since = day(since);
                add_change(
                    &tx,
                    id,
                    ChangeSeed {
                        kind: codes::change_type::EARLY_RETIRE,
                        date: since,
                        before: fields("在岗", Some(first_department)),
                        after: fields("内退", Some(first_department)),
                        before_ref: snapshot(
                            codes::status::ON_DUTY,
                            Some(first_department),
                            joined,
                        ),
                        after_ref: snapshot(
                            codes::status::EARLY_RETIRED,
                            Some(first_department),
                            joined,
                        ),
                    },
                    at,
                    by,
                )?;
                let mut early = EarlyRetirement {
                    id: RecordId(0),
                    employee_id: id,
                    start_date: since,
                    allowance_before_tax_cents: pay::early_retirement_before_tax(seed.name)
                        .filter(|_| !only_missing),
                    allowance_after_tax_cents: None,
                    voided: false,
                };
                repo::records::insert_early_retirement(&tx, &mut early, at, by)?;
            }
            // 二期工资示例（WP39）：上月 1 日起待岗。档案状态是待岗（status_of），
            // 留一条带编号快照的履历（演示版里可以撤销）
            Some(SeedAfter::StandbyFromLastMonth) => {
                let since = pay::demo_day(this_month.previous().expect("示例月份在合理范围"), 1);
                add_change(
                    &tx,
                    id,
                    ChangeSeed {
                        kind: codes::change_type::STANDBY,
                        date: since,
                        before: fields("在岗", Some(first_department)),
                        after: fields("待岗", Some(first_department)),
                        before_ref: snapshot(
                            codes::status::ON_DUTY,
                            Some(first_department),
                            joined,
                        ),
                        after_ref: snapshot(codes::status::STANDBY, Some(first_department), joined),
                    },
                    at,
                    by,
                )?;
            }
            // 二期工资示例：本月 15 日辞职。当月离职的人仍在当月名单里、按在职天数折算
            Some(SeedAfter::LeavesThisMonth) => {
                let date = pay::demo_day(this_month, 15);
                add_departure(&tx, id, date, "resign", at, by)?;
                add_change(
                    &tx,
                    id,
                    ChangeSeed {
                        kind: codes::change_type::LEAVE,
                        date,
                        before: fields("在岗", Some(first_department)),
                        after: fields("离职", Some(first_department)),
                        before_ref: snapshot(
                            codes::status::ON_DUTY,
                            Some(first_department),
                            joined,
                        ),
                        after_ref: snapshot(codes::status::LEFT, Some(first_department), joined),
                    },
                    at,
                    by,
                )?;
            }
            // 二期工资示例：本月 10 日入职。入职履历已经按动态的 `joined` 登过了，档案日期也是它，没有别的经历
            Some(SeedAfter::JoinsThisMonth) => {}
        }
    }

    let mut filled_parameters = Vec::new();
    if only_missing {
        // 补已有的库：示例要用的参数只在还没设置时填上；已经有的（包括使用者改过、清空的）不动
        for (key, value) in sample_retirement_parameters() {
            if repo::system::parameter(&tx, key)?.is_none() {
                repo::system::set_parameter(&tx, key, &value, None, "示例数据", at, by)?;
                filled_parameters.push(key);
            }
        }
    } else {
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
        for (key, value) in sample_retirement_parameters() {
            repo::system::set_parameter(&tx, key, &value, None, "示例数据", at, by)?;
        }
    }
    // 二期工资示例（WP39）：在同一个事务里、参数写完之后做（交付分册 3.10）。走各用例的 `_in` 主体，
    // 和服务层的真实写入路径一模一样；幂等（编辑中和已封账的演示月份都在就什么都不补，
    // 已经有两个演示月份的库不再回插更早的月份）。
    // 它填的工资规则的键也记进 filled_parameters（交付分册 3.11）
    let demo = pay::pay_demo_in(&tx, this_month, at, by, only_missing)?;
    // 它填的工资规则的键跟在退休参数后面（交付分册 3.11：填了的都记进 filled_parameters）
    let mut parameters = filled_parameters;
    parameters.extend(demo.filled_parameters);
    tx.commit()?;
    Ok(TopUp {
        added,
        filled_parameters: parameters,
        payroll: demo.months,
        payroll_skipped: demo.skipped,
        social_auto_enabled: demo.social_enabled,
        social_note: demo.social_note,
    })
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
