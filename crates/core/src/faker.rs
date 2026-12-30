//! Made-up test data for `{{$randomEmail}}` and the like, under the names
//! Postman gives its dynamic variables, so imported collections keep working.
//! Values are plausible rather than real: names, places and words come from
//! small built-in lists, and every hostname is under `example.*`.

use crate::model::{Millis, now_ms};

/// Every name [`fake`] answers to, in the order completion lists them.
pub const NAMES: &[&str] = &[
    "$guid",
    "$randomUUID",
    "$timestamp",
    "$isoTimestamp",
    "$randomInt",
    "$randomBoolean",
    "$randomAlphaNumeric",
    "$randomHexadecimal",
    "$randomFirstName",
    "$randomLastName",
    "$randomFullName",
    "$randomNamePrefix",
    "$randomNameSuffix",
    "$randomUserName",
    "$randomEmail",
    "$randomExampleEmail",
    "$randomPassword",
    "$randomPhoneNumber",
    "$randomJobTitle",
    "$randomCompanyName",
    "$randomDepartment",
    "$randomProductName",
    "$randomPrice",
    "$randomCurrencyCode",
    "$randomBankAccount",
    "$randomCreditCardMask",
    "$randomCity",
    "$randomStreetName",
    "$randomStreetAddress",
    "$randomCountry",
    "$randomCountryCode",
    "$randomLatitude",
    "$randomLongitude",
    "$randomDomainName",
    "$randomDomainWord",
    "$randomUrl",
    "$randomIP",
    "$randomIPV6",
    "$randomMACAddress",
    "$randomUserAgent",
    "$randomProtocol",
    "$randomSemver",
    "$randomLocale",
    "$randomColor",
    "$randomHexColor",
    "$randomFileName",
    "$randomFileExt",
    "$randomMimeType",
    "$randomDatePast",
    "$randomDateFuture",
    "$randomDateRecent",
    "$randomWeekday",
    "$randomMonth",
    "$randomWord",
    "$randomWords",
    "$randomLoremWord",
    "$randomLoremWords",
    "$randomLoremSentence",
    "$randomLoremParagraph",
    "$randomLoremSlug",
];

const FIRST: &[&str] = &[
    "Ann", "Bao", "Carlos", "Chloe", "Daniel", "Emma", "Farah", "Hiro", "Isabel", "Jamal", "Kim", "Lan", "Liam",
    "Maria", "Minh", "Noah", "Olivia", "Priya", "Quang", "Sofia", "Tuan", "Yuki", "Zara", "Lucas",
];
const LAST: &[&str] = &[
    "Nguyen", "Smith", "Garcia", "Tran", "Müller", "Rossi", "Kim", "Silva", "Khan", "Le", "Brown", "Dubois", "Tanaka",
    "Pham", "Johnson", "Novak", "Haddad", "Okafor", "Larsen", "Wilson",
];
const PREFIX: &[&str] = &["Mr.", "Ms.", "Mrs.", "Dr.", "Prof."];
const SUFFIX: &[&str] = &["Jr.", "Sr.", "II", "III", "PhD", "MD"];
const JOB_LEVEL: &[&str] = &["Senior", "Lead", "Junior", "Principal", "Chief", "Associate"];
const JOB_AREA: &[&str] = &["Product", "Data", "Security", "Marketing", "Operations", "Platform", "Customer"];
const JOB_ROLE: &[&str] = &["Engineer", "Designer", "Analyst", "Manager", "Architect", "Consultant", "Officer"];
const COMPANY_WORD: &[&str] =
    &["Blue", "River", "Summit", "Lotus", "Nova", "Pixel", "Harbor", "Atlas", "Cedar", "Orbit", "Maple", "Quantum"];
const COMPANY_KIND: &[&str] = &["Labs", "Group", "Systems", "Works", "Co.", "Inc.", "Studio", "Partners"];
const DEPARTMENT: &[&str] = &["Sales", "Engineering", "Finance", "Support", "Legal", "Design", "Research", "HR"];
const ADJECTIVE: &[&str] =
    &["Ergonomic", "Rustic", "Sleek", "Handmade", "Smart", "Practical", "Gorgeous", "Compact", "Wireless", "Recycled"];
const MATERIAL: &[&str] = &["Steel", "Wooden", "Cotton", "Granite", "Bamboo", "Leather", "Glass", "Rubber"];
const PRODUCT: &[&str] = &["Chair", "Lamp", "Keyboard", "Bottle", "Backpack", "Table", "Mug", "Watch", "Shoes"];
const CURRENCY: &[&str] = &["USD", "EUR", "VND", "JPY", "GBP", "SGD", "AUD", "KRW"];
const CITY: &[&str] = &[
    "Hanoi", "Da Nang", "Lisbon", "Osaka", "Toronto", "Nairobi", "Lyon", "Austin", "Seoul", "Porto", "Cusco", "Hue",
    "Bergen", "Adelaide",
];
const STREET: &[&str] = &["Oak", "Lake", "Hill", "Le Loi", "Station", "Park", "Mill", "River", "Garden", "King"];
const STREET_KIND: &[&str] = &["Street", "Avenue", "Road", "Lane", "Boulevard", "Way"];
const COUNTRY: &[(&str, &str)] = &[
    ("Vietnam", "VN"),
    ("Japan", "JP"),
    ("Portugal", "PT"),
    ("Canada", "CA"),
    ("Kenya", "KE"),
    ("France", "FR"),
    ("United States", "US"),
    ("South Korea", "KR"),
    ("Peru", "PE"),
    ("Norway", "NO"),
    ("Australia", "AU"),
    ("Germany", "DE"),
];
const TLD: &[&str] = &["example.com", "example.net", "example.org"];
const LOCALE: &[&str] = &["en", "vi", "ja", "fr", "de", "es", "pt_BR", "ko", "zh_CN"];
const COLOR: &[&str] = &["red", "teal", "orange", "violet", "indigo", "olive", "salmon", "gold", "navy", "plum"];
const FILE_EXT: &[(&str, &str)] = &[
    ("json", "application/json"),
    ("pdf", "application/pdf"),
    ("png", "image/png"),
    ("jpg", "image/jpeg"),
    ("csv", "text/csv"),
    ("txt", "text/plain"),
    ("xml", "application/xml"),
    ("zip", "application/zip"),
    ("mp4", "video/mp4"),
];
const WEEKDAY: &[&str] = &["Monday", "Tuesday", "Wednesday", "Thursday", "Friday", "Saturday", "Sunday"];
const MONTH: &[&str] = &[
    "January",
    "February",
    "March",
    "April",
    "May",
    "June",
    "July",
    "August",
    "September",
    "October",
    "November",
    "December",
];
const WORD: &[&str] = &[
    "bridge", "signal", "garden", "pixel", "harbor", "matrix", "copper", "orbit", "lantern", "meadow", "vector",
    "ember", "canyon", "relay", "falcon", "quartz", "pepper", "nimbus", "cobalt", "willow",
];
const LOREM: &[&str] = &[
    "lorem",
    "ipsum",
    "dolor",
    "sit",
    "amet",
    "consectetur",
    "adipiscing",
    "elit",
    "sed",
    "do",
    "eiusmod",
    "tempor",
    "incididunt",
    "ut",
    "labore",
    "et",
    "dolore",
    "magna",
    "aliqua",
    "enim",
    "minim",
    "veniam",
    "quis",
    "nostrud",
    "exercitation",
    "ullamco",
    "laboris",
    "nisi",
    "aliquip",
    "commodo",
];
const USER_AGENT: &[&str] = &[
    "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0 Safari/537.36",
    "Mozilla/5.0 (Macintosh; Intel Mac OS X 14_5) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/17.5 Safari/605.1.15",
    "Mozilla/5.0 (X11; Ubuntu; Linux x86_64; rv:133.0) Gecko/20100101 Firefox/133.0",
    "Mozilla/5.0 (iPhone; CPU iPhone OS 17_5 like Mac OS X) AppleWebKit/605.1.15 (KHTML, like Gecko) Mobile/15E148",
];

/// Random numbers from the operating system, by way of a v4 UUID.
fn next() -> u64 {
    let bytes = *uuid::Uuid::new_v4().as_bytes();
    u64::from_le_bytes(bytes[..8].try_into().expect("16 bytes"))
}

/// A whole number from `low` to `high`, both included.
fn between(low: u64, high: u64) -> u64 {
    low + next() % (high - low + 1)
}

fn pick<T: Copy>(list: &[T]) -> T {
    list[next() as usize % list.len()]
}

fn chars(len: usize, alphabet: &[u8]) -> String {
    (0..len).map(|_| pick(alphabet) as char).collect()
}

fn digits(len: usize) -> String {
    chars(len, b"0123456789")
}

fn words(list: &[&str], count: usize) -> String {
    (0..count).map(|_| pick(list)).collect::<Vec<_>>().join(" ")
}

/// `ascii` for hostnames and user names: lower case, letters only.
fn ascii(text: &str) -> String {
    text.chars()
        .filter_map(|c| match c {
            'ü' => Some('u'),
            c if c.is_ascii_alphanumeric() => Some(c.to_ascii_lowercase()),
            _ => None,
        })
        .collect()
}

fn sentence() -> String {
    let mut text = words(LOREM, between(6, 12) as usize);
    if let Some(first) = text.get_mut(..1) {
        first.make_ascii_uppercase();
    }
    text + "."
}

fn date(ms: Millis) -> String {
    crate::har_export::iso_time(ms)
}

const DAY: i64 = 86_400_000;

/// A fresh made-up value for `name`, one of [`NAMES`]; `None` for any other.
pub fn fake(name: &str) -> Option<String> {
    let now = now_ms();
    let hex = b"0123456789abcdef";
    Some(match name {
        "$guid" | "$randomUUID" => uuid::Uuid::new_v4().to_string(),
        "$timestamp" => now.div_euclid(1000).to_string(),
        "$isoTimestamp" => date(now),
        "$randomInt" => between(0, 1000).to_string(),
        "$randomBoolean" => (next() % 2 == 0).to_string(),
        "$randomAlphaNumeric" => chars(1, b"abcdefghijklmnopqrstuvwxyz0123456789"),
        "$randomHexadecimal" => format!("0x{}", chars(1, hex)),
        "$randomFirstName" => pick(FIRST).into(),
        "$randomLastName" => pick(LAST).into(),
        "$randomFullName" => format!("{} {}", pick(FIRST), pick(LAST)),
        "$randomNamePrefix" => pick(PREFIX).into(),
        "$randomNameSuffix" => pick(SUFFIX).into(),
        "$randomUserName" => format!("{}.{}{}", ascii(pick(FIRST)), ascii(pick(LAST)), between(1, 99)),
        "$randomEmail" | "$randomExampleEmail" => {
            format!("{}.{}{}@{}", ascii(pick(FIRST)), ascii(pick(LAST)), between(1, 99), pick(TLD))
        }
        "$randomPassword" => chars(15, b"abcdefghijkmnopqrstuvwxyzABCDEFGHJKLMNPQRSTUVWXYZ23456789"),
        "$randomPhoneNumber" => format!("{}-{}-{}", between(200, 989), digits(3), digits(4)),
        "$randomJobTitle" => format!("{} {} {}", pick(JOB_LEVEL), pick(JOB_AREA), pick(JOB_ROLE)),
        "$randomCompanyName" => format!("{} {} {}", pick(COMPANY_WORD), pick(COMPANY_WORD), pick(COMPANY_KIND)),
        "$randomDepartment" => pick(DEPARTMENT).into(),
        "$randomProductName" => format!("{} {} {}", pick(ADJECTIVE), pick(MATERIAL), pick(PRODUCT)),
        "$randomPrice" => format!("{}.{:02}", between(1, 999), between(0, 99)),
        "$randomCurrencyCode" => pick(CURRENCY).into(),
        "$randomBankAccount" => digits(8),
        "$randomCreditCardMask" => digits(4),
        "$randomCity" => pick(CITY).into(),
        "$randomStreetName" => format!("{} {}", pick(STREET), pick(STREET_KIND)),
        "$randomStreetAddress" => format!("{} {} {}", between(1, 9999), pick(STREET), pick(STREET_KIND)),
        "$randomCountry" => pick(COUNTRY).0.into(),
        "$randomCountryCode" => pick(COUNTRY).1.into(),
        "$randomLatitude" => format!("{:.4}", between(0, 1_800_000) as f64 / 10_000.0 - 90.0),
        "$randomLongitude" => format!("{:.4}", between(0, 3_600_000) as f64 / 10_000.0 - 180.0),
        "$randomDomainWord" => ascii(pick(COMPANY_WORD)) + "-" + pick(WORD),
        "$randomDomainName" => format!("{}-{}.{}", ascii(pick(COMPANY_WORD)), pick(WORD), pick(TLD)),
        "$randomUrl" => format!("https://{}-{}.{}", ascii(pick(COMPANY_WORD)), pick(WORD), pick(TLD)),
        "$randomIP" => format!("{}.{}.{}.{}", between(1, 254), between(0, 255), between(0, 255), between(1, 254)),
        "$randomIPV6" => (0..8).map(|_| chars(4, hex)).collect::<Vec<_>>().join(":"),
        "$randomMACAddress" => (0..6).map(|_| chars(2, hex)).collect::<Vec<_>>().join(":"),
        "$randomUserAgent" => pick(USER_AGENT).into(),
        "$randomProtocol" => pick(&["http", "https"]).into(),
        "$randomSemver" => format!("{}.{}.{}", between(0, 9), between(0, 20), between(0, 30)),
        "$randomLocale" => pick(LOCALE).into(),
        "$randomColor" => pick(COLOR).into(),
        "$randomHexColor" => format!("#{}", chars(6, hex)),
        "$randomFileExt" => pick(FILE_EXT).0.into(),
        "$randomFileName" => format!("{}_{}.{}", pick(WORD), pick(WORD), pick(FILE_EXT).0),
        "$randomMimeType" => pick(FILE_EXT).1.into(),
        "$randomDatePast" => date(now - between(DAY as u64, 365 * DAY as u64) as i64),
        "$randomDateFuture" => date(now + between(DAY as u64, 365 * DAY as u64) as i64),
        "$randomDateRecent" => date(now - between(60_000, DAY as u64) as i64),
        "$randomWeekday" => pick(WEEKDAY).into(),
        "$randomMonth" => pick(MONTH).into(),
        "$randomWord" => pick(WORD).into(),
        "$randomWords" => words(WORD, between(2, 4) as usize),
        "$randomLoremWord" => pick(LOREM).into(),
        "$randomLoremWords" => words(LOREM, 3),
        "$randomLoremSentence" => sentence(),
        "$randomLoremParagraph" => (0..3).map(|_| sentence()).collect::<Vec<_>>().join(" "),
        "$randomLoremSlug" => words(LOREM, 3).replace(' ', "-"),
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_name_makes_a_value() {
        for name in NAMES {
            let value = fake(name).unwrap_or_else(|| panic!("{name} makes nothing"));
            assert!(!value.is_empty(), "{name}");
        }
        assert_eq!(fake("$nope"), None);
        assert_eq!(fake("randomEmail"), None);
    }

    #[test]
    fn values_have_the_right_shape() {
        for _ in 0..50 {
            let email = fake("$randomEmail").unwrap();
            let (user, host) = email.split_once('@').unwrap();
            assert!(user.chars().all(|c| c.is_ascii_alphanumeric() || c == '.'), "{email}");
            assert!(host.starts_with("example."), "{email}");
            let ip: Vec<u16> = fake("$randomIP").unwrap().split('.').map(|p| p.parse().unwrap()).collect();
            assert!(ip.len() == 4 && ip.iter().all(|p| *p <= 255));
            let n: u64 = fake("$randomInt").unwrap().parse().unwrap();
            assert!(n <= 1000);
            let lat: f64 = fake("$randomLatitude").unwrap().parse().unwrap();
            assert!((-90.0..=90.0).contains(&lat));
            assert!(fake("$randomDatePast").unwrap() < fake("$isoTimestamp").unwrap());
            assert!(fake("$randomDateFuture").unwrap() > fake("$isoTimestamp").unwrap());
            assert_eq!(fake("$randomHexColor").unwrap().len(), 7);
            assert_eq!(fake("$randomMACAddress").unwrap().len(), 17);
            assert!(fake("$randomLoremSentence").unwrap().ends_with('.'));
        }
        assert_ne!(fake("$randomPassword"), fake("$randomPassword"));
    }
}
