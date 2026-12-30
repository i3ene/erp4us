//! Countries as other systems write them in their files: by name instead of by code.
use crate::article_search::normalize_name;

/// The countries the forms offer, by their German and English names.
const NAMES: &[(&str, &[&str])] = &[
    ("AT", &["Österreich", "Austria"]),
    ("AU", &["Australien", "Australia"]),
    ("BE", &["Belgien", "Belgium"]),
    ("BG", &["Bulgarien", "Bulgaria"]),
    ("BR", &["Brasilien", "Brazil"]),
    ("CA", &["Kanada", "Canada"]),
    ("CH", &["Schweiz", "Switzerland"]),
    ("CN", &["China"]),
    ("CY", &["Zypern", "Cyprus"]),
    ("CZ", &["Tschechien", "Czechia", "Czech Republic"]),
    ("DE", &["Deutschland", "Germany"]),
    ("DK", &["Dänemark", "Denmark"]),
    ("EE", &["Estland", "Estonia"]),
    ("ES", &["Spanien", "Spain"]),
    ("FI", &["Finnland", "Finland"]),
    ("FR", &["Frankreich", "France"]),
    (
        "GB",
        &[
            "Vereinigtes Königreich",
            "Großbritannien",
            "United Kingdom",
            "Great Britain",
        ],
    ),
    ("GR", &["Griechenland", "Greece"]),
    ("HR", &["Kroatien", "Croatia"]),
    ("HU", &["Ungarn", "Hungary"]),
    ("IE", &["Irland", "Ireland"]),
    ("IN", &["Indien", "India"]),
    ("IS", &["Island", "Iceland"]),
    ("IT", &["Italien", "Italy"]),
    ("JP", &["Japan"]),
    ("KR", &["Südkorea", "South Korea"]),
    ("LI", &["Liechtenstein"]),
    ("LT", &["Litauen", "Lithuania"]),
    ("LU", &["Luxemburg", "Luxembourg"]),
    ("LV", &["Lettland", "Latvia"]),
    ("MT", &["Malta"]),
    ("MX", &["Mexiko", "Mexico"]),
    ("NL", &["Niederlande", "Netherlands", "Holland"]),
    ("NO", &["Norwegen", "Norway"]),
    ("NZ", &["Neuseeland", "New Zealand"]),
    ("PL", &["Polen", "Poland"]),
    ("PT", &["Portugal"]),
    ("RO", &["Rumänien", "Romania"]),
    ("RS", &["Serbien", "Serbia"]),
    ("SE", &["Schweden", "Sweden"]),
    ("SG", &["Singapur", "Singapore"]),
    ("SI", &["Slowenien", "Slovenia"]),
    ("SK", &["Slowakei", "Slovakia"]),
    ("TR", &["Türkei", "Turkey"]),
    ("UA", &["Ukraine"]),
    ("US", &["USA", "Vereinigte Staaten", "United States"]),
    ("ZA", &["Südafrika", "South Africa"]),
];

/// The code of a country written as its code or its name; any other text comes back in capitals
/// for the caller to refuse.
pub(crate) fn code(text: &str) -> String {
    let wanted = normalize_name(text.trim());
    NAMES
        .iter()
        .find(|(_, names)| names.iter().any(|name| normalize_name(name) == wanted))
        .map_or_else(
            || text.trim().to_uppercase(),
            |(code, _)| (*code).to_owned(),
        )
}

#[cfg(test)]
mod tests {
    use super::code;

    #[test]
    fn a_country_is_read_by_code_or_name() {
        for (text, country) in [
            ("de", "DE"),
            ("Deutschland", "DE"),
            (" ÖSTERREICH ", "AT"),
            ("Switzerland", "CH"),
            ("Grossbritannien", "GB"),
            ("KE", "KE"),
            ("Atlantis", "ATLANTIS"),
        ] {
            assert_eq!(code(text), country);
        }
    }
}
