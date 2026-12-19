//! 居民身份证号码的校验与信息提取（GB 11643-1999）。
//!
//! 18 位号码：前 6 位是地址码，第 7 到 14 位是出生日期，第 15 到 17 位是顺序码
//!（第 17 位奇数是男性、偶数是女性），第 18 位是校验位。只有居民身份证做校验位校验，
//! 护照等其他证件在系统里只当文本保存。

use jiff::civil::Date;
use thiserror::Error;

/// 校验位用的加权因子。
const WEIGHTS: [u32; 17] = [7, 9, 10, 5, 8, 4, 2, 1, 6, 3, 7, 9, 10, 5, 8, 4, 2];
/// 余数 0 到 10 对应的校验位。
const CHECK_CODES: [u8; 11] = *b"10X98765432";

/// 性别。编码与数据字典「性别」的预置取值一致。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Sex {
    Male,
    Female,
}

impl Sex {
    /// 数据字典里的编码。
    pub const fn code(self) -> &'static str {
        match self {
            Sex::Male => "male",
            Sex::Female => "female",
        }
    }

    /// 界面上显示的名称。
    pub const fn label(self) -> &'static str {
        match self {
            Sex::Male => "男",
            Sex::Female => "女",
        }
    }
}

/// 校验通过的身份证号码和从号码里读出来的信息。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IdCard {
    /// 号码原文（大写 X）。
    pub number: String,
    pub birth_date: Date,
    pub sex: Sex,
}

/// 身份证号不合格的原因，每一种都对应一句给使用者看的话。
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum IdCardError {
    #[error("身份证号应该是 18 位，现在是 {0} 位")]
    Length(usize),
    #[error("身份证号里有不是数字的字符（只有最后一位可以是 X）")]
    InvalidCharacters,
    #[error("身份证号的出生日期部分不合法")]
    InvalidBirthDate,
    #[error("身份证号的校验位不对，请核对有没有抄错")]
    Checksum,
    #[error("这是 15 位的旧式身份证号，请换成 18 位的新号码")]
    OldFifteenDigit,
}

/// 号码里是否带掩码符号（脱敏文件里的值）。
pub fn is_masked(number: &str) -> bool {
    number.contains('*')
}

/// 校验一个 18 位居民身份证号码。
pub fn validate(number: &str) -> Result<IdCard, IdCardError> {
    let number = number.trim().to_ascii_uppercase();
    let digits: Vec<char> = number.chars().collect();
    if digits.len() == 15 {
        return Err(IdCardError::OldFifteenDigit);
    }
    if digits.len() != 18 {
        return Err(IdCardError::Length(digits.len()));
    }
    if !digits[..17].iter().all(char::is_ascii_digit)
        || !(digits[17].is_ascii_digit() || digits[17] == 'X')
    {
        return Err(IdCardError::InvalidCharacters);
    }
    let value = |from: usize, to: usize| -> i32 {
        digits[from..to].iter().fold(0, |acc, ch| {
            acc * 10 + ch.to_digit(10).expect("前 17 位都是数字") as i32
        })
    };
    let narrow = |value: i32| i8::try_from(value).expect("月份和日期都在一位到两位数之间");
    let birth_date = Date::new(
        i16::try_from(value(6, 10)).expect("四位数的年份"),
        narrow(value(10, 12)),
        narrow(value(12, 14)),
    )
    .map_err(|_| IdCardError::InvalidBirthDate)?;
    let expected = check_digit(&number[..17]).expect("前 17 位都是数字");
    if digits[17] != expected {
        return Err(IdCardError::Checksum);
    }
    let sex = if digits[16].to_digit(10).expect("第 17 位是数字") % 2 == 1 {
        Sex::Male
    } else {
        Sex::Female
    };
    Ok(IdCard {
        number,
        birth_date,
        sex,
    })
}

/// 给出号码的前 17 位，算出校验位；前 17 位不是 17 个数字时返回 `None`。
/// 生成示例、测试用的号码时用它，保证号码能通过 [`validate`]。
pub fn check_digit(body: &str) -> Option<char> {
    let digits: Vec<char> = body.chars().collect();
    if digits.len() != 17 {
        return None;
    }
    let mut sum = 0u32;
    for (ch, weight) in digits.iter().zip(WEIGHTS) {
        sum += ch.to_digit(10)? * weight;
    }
    Some(CHECK_CODES[(sum % 11) as usize] as char)
}

/// 15 位的旧式号码：只读出生日期和性别，不参与校验位。不是 15 位纯数字时返回 `None`。
pub fn fifteen_digit_info(number: &str) -> Option<(Date, Sex)> {
    let digits: Vec<char> = number.trim().chars().collect();
    if digits.len() != 15 || !digits.iter().all(char::is_ascii_digit) {
        return None;
    }
    let value = |from: usize, to: usize| -> i32 {
        digits[from..to].iter().fold(0, |acc, ch| {
            acc * 10 + ch.to_digit(10).expect("都是数字") as i32
        })
    };
    let year = 1900 + value(6, 8);
    let birth_date = Date::new(
        i16::try_from(year).ok()?,
        i8::try_from(value(8, 10)).ok()?,
        i8::try_from(value(10, 12)).ok()?,
    )
    .ok()?;
    let sex = if value(12, 15) % 2 == 1 {
        Sex::Male
    } else {
        Sex::Female
    };
    Some((birth_date, sex))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 编造的测试号码：地址码和顺序码随意，出生日期 1988-04-12，校验位按算法算出来。
    fn make(area: &str, birth: &str, sequence: &str) -> String {
        let body = format!("{area}{birth}{sequence}");
        let sum: u32 = body
            .bytes()
            .zip(WEIGHTS)
            .map(|(byte, weight)| u32::from(byte - b'0') * weight)
            .sum();
        format!("{body}{}", CHECK_CODES[(sum % 11) as usize] as char)
    }

    #[test]
    fn a_valid_number_passes_and_yields_birth_date_and_sex() {
        let male = make("320102", "19880412", "017");
        let card = validate(&male).expect("校验位正确");
        assert_eq!(card.birth_date, Date::new(1988, 4, 12).unwrap());
        assert_eq!(card.sex, Sex::Male);
        assert_eq!(card.number, male);

        let female = make("110101", "19920229", "042");
        let card = validate(&female).expect("校验位正确");
        assert_eq!(card.birth_date, Date::new(1992, 2, 29).unwrap());
        assert_eq!(card.sex, Sex::Female);
    }

    #[test]
    fn a_wrong_check_digit_is_rejected() {
        let number = make("320102", "19880412", "017");
        let mut wrong = number.clone();
        wrong.pop();
        wrong.push('0');
        assert_eq!(validate(&wrong), Err(IdCardError::Checksum));
    }

    #[test]
    fn length_and_characters_are_checked() {
        assert_eq!(validate(""), Err(IdCardError::Length(0)));
        assert_eq!(validate("32010219880412001"), Err(IdCardError::Length(17)));
        assert_eq!(
            validate("32010219880412ABCD"),
            Err(IdCardError::InvalidCharacters)
        );
        let number = make("320102", "19880412", "017");
        assert_eq!(
            validate(&format!(" {number} ")),
            validate(&number),
            "首尾空白不算"
        );
    }

    #[test]
    fn an_impossible_birth_date_is_rejected() {
        // 出生日期 20230229 不存在；校验位按同样的算法算出来，所以只可能是日期这一关拦下
        assert_eq!(
            validate(&make("320102", "20230229", "018")),
            Err(IdCardError::InvalidBirthDate)
        );
        assert_eq!(
            validate(&make("320102", "19881312", "018")),
            Err(IdCardError::InvalidBirthDate)
        );
    }

    #[test]
    fn fifteen_digit_numbers_are_recognized_not_validated() {
        // 顺序码 017：第 17 位是奇数，男性
        let old = "320102880412017";
        assert_eq!(validate(old), Err(IdCardError::OldFifteenDigit));
        let (birth, sex) = fifteen_digit_info(old).expect("15 位纯数字");
        assert_eq!(birth, Date::new(1988, 4, 12).unwrap());
        assert_eq!(sex, Sex::Male);
        assert_eq!(fifteen_digit_info("32010288041201"), None);
        assert_eq!(fifteen_digit_info("320102880412ABC"), None);
    }

    #[test]
    fn the_check_digit_can_be_x_and_lower_case_x_is_accepted() {
        // 找一个余数是 2（校验位 X）的顺序码
        let mut number = String::new();
        for sequence in 0..1000 {
            let candidate = make("320102", "19880412", &format!("{sequence:03}"));
            if candidate.ends_with('X') {
                number = candidate;
                break;
            }
        }
        assert!(number.ends_with('X'), "总有一个顺序码的校验位是 X");
        assert_eq!(validate(&number).unwrap().number, number);
        assert_eq!(validate(&number.replace('X', "x")).unwrap().number, number);
        assert!(is_masked("3201**********0018"));
        assert!(!is_masked(&number));
    }
}
