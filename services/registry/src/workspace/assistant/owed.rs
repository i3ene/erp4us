//! "Was schuldet uns Muster GmbH?": the open invoices of one customer, by name or code, and what
//! they add up to.
use super::{Language, amount};
use nabs_assistant_tools::Table;

const SHAPES: &[(&str, &str, Language)] = &[
    ("was schuldet uns ", "", Language::German),
    ("wie viel schuldet uns ", "", Language::German),
    ("wieviel schuldet uns ", "", Language::German),
    ("wie viel geld schuldet uns ", "", Language::German),
    ("hat ", " alles bezahlt", Language::German),
    ("hat ", " schon alles bezahlt", Language::German),
    ("offene posten von ", "", Language::German),
    ("welche offenen posten hat ", "", Language::German),
    ("what does ", " owe us", Language::English),
    ("what does ", " still owe us", Language::English),
    ("how much does ", " owe us", Language::English),
    ("how much does ", " still owe us", Language::English),
    ("has ", " paid everything", Language::English),
    ("open items of ", "", Language::English),
];

/// The customer as the question writes it. `text` is the question in lower case, `question` the
/// same words as typed.
pub(super) fn recognize(text: &str, question: &str) -> Option<(String, Language)> {
    SHAPES.iter().find_map(|(before, after, language)| {
        let mut name = text.strip_prefix(before)?.strip_suffix(after)?;
        for word in ["der kunde ", "die firma ", "kunde ", "firma ", "customer "] {
            name = name.strip_prefix(word).unwrap_or(name);
        }
        name = name.strip_suffix(" noch").unwrap_or(name);
        let pronoun = matches!(
            name,
            "" | "noch" | "der kunde" | "er" | "sie" | "the customer" | "it" | "everybody"
        );
        if pronoun || name.len() > 120 {
            return None;
        }
        // The same place in the question as typed, unless lower case moved it.
        let typed = (text.len() <= question.len())
            .then(|| text.find(name))
            .flatten()
            .and_then(|start| question.get(start..start + name.len()))
            .filter(|typed| typed.to_lowercase() == name);
        Some((typed.unwrap_or(name).to_owned(), *language))
    })
}

/// The customer of every row, when it is the same one.
pub(super) fn only_customer(table: &Table) -> Option<&str> {
    let mut names = table.rows.iter().map(|row| row.get("customer")?.as_str());
    let first = names.next()??;
    names.all(|name| name == Some(first)).then_some(first)
}

/// What the open invoices say, before they are listed.
pub(super) fn text(customer: &str, table: &Table, english: bool) -> String {
    let language = if english {
        Language::English
    } else {
        Language::German
    };
    let who = match only_customer(table) {
        Some(name) => name.to_owned(),
        None if english => format!("“{customer}”"),
        None => format!("„{customer}“"),
    };
    let sum = table.sums.first();
    match (table.total, sum, english) {
        // Sales gives a sum only for a customer it knows.
        (0, None, true) => format!("There is no invoice to {who} that you may see."),
        (0, None, false) => format!("Es gibt keine Rechnung an {who}, die du sehen darfst."),
        (0, Some(_), true) => format!("{who}: no invoice is open."),
        (0, Some(_), false) => format!("{who}: Es ist keine Rechnung offen."),
        (count, Some(sum), _) => {
            let open = amount::of_value(&sum.sum, language);
            let invoices = match (count, english) {
                (1, true) => "invoice",
                (_, true) => "invoices",
                (1, false) => "Rechnung",
                (_, false) => "Rechnungen",
            };
            if english {
                format!("{who}: {open} open in {count} {invoices}.")
            } else {
                format!("{who}: {open} offen aus {count} {invoices}.")
            }
        }
        (count, None, true) => format!("{who}: {count} open invoices."),
        (count, None, false) => format!("{who}: {count} offene Rechnungen."),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};

    #[test]
    fn the_customer_is_taken_as_typed() {
        for (question, name) in [
            ("Was schuldet uns Muster GmbH", Some("Muster GmbH")),
            (
                "Was schuldet uns der Kunde Müller & Söhne noch",
                Some("Müller & Söhne"),
            ),
            ("Hat K-10007 alles bezahlt", Some("K-10007")),
            (
                "How much does Synthetic Works owe us",
                Some("Synthetic Works"),
            ),
            ("Was schuldet uns der Kunde noch", None),
            ("Wem schulden wir Geld", None),
        ] {
            let found = recognize(&question.to_lowercase(), question);
            assert_eq!(
                found.as_ref().map(|(name, _)| name.as_str()),
                name,
                "{question}"
            );
        }
    }

    #[test]
    fn nothing_open_is_only_said_about_a_customer_who_has_invoices() {
        let said = |customers: &[&str], sum: Value, english| {
            let rows: Vec<Value> = customers.iter().map(|c| json!({"customer": c})).collect();
            let table: Table = serde_json::from_value(json!({
                "kind": "invoice", "columns": [], "rows": rows, "total": customers.len(),
                "sums": sum, "query": {"tool": "open_invoices", "arguments": {}}
            }))
            .unwrap();
            text("Muster", &table, english)
        };
        let sum = |amount: &str| {
            json!([{"key": "remaining", "label": "Balance",
                    "sum": {"amount": amount, "currency": "EUR"}}])
        };
        assert_eq!(
            said(&["Muster GmbH"; 2], sum("1234.50"), false),
            "Muster GmbH: 1.234,50 € offen aus 2 Rechnungen."
        );
        assert_eq!(
            said(&["Muster GmbH", "Mustermann AG"], sum("10.00"), true),
            "“Muster”: EUR 10.00 open in 2 invoices."
        );
        assert_eq!(
            said(&[], sum("0.00"), false),
            "„Muster“: Es ist keine Rechnung offen."
        );
        assert_eq!(
            said(&[], json!([]), false),
            "Es gibt keine Rechnung an „Muster“, die du sehen darfst."
        );
    }
}
