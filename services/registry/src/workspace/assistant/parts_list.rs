//! The draft of a bill of materials with all its lines. Releasing it stays with a person in
//! Manufacturing, who checks it there first.
use super::{
    Kind, Prepared,
    actions::{self, Amount, Item, Wanted},
    papers,
    process::{Run, text},
};
use crate::workspace::owner::Owner;
use axum::http::{Method, StatusCode};
use serde_json::{Value, json};

/// As many lines as one version has.
pub(super) const MAX_LINES: usize = 100;
const IMPORT: &str = "/v1/manufacturing/boms:import";

/// As many assemblies as one proposal has below the article.
pub(super) const MAX_ASSEMBLIES: usize = 30;
/// As many lines as a person still checks in one proposal.
const MAX_ALL_LINES: usize = 300;
/// As deep, and as many parts with every use counted, as Manufacturing takes.
const MAX_DEPTH: usize = 16;
const MAX_PARTS: usize = 1000;

type Line = (String, String, Amount);

/// An article that is built, and its parts.
struct List {
    sku: String,
    name: String,
    lines: Vec<Line>,
}

impl List {
    fn article(&self) -> Value {
        json!({"sku": self.sku, "name": self.name})
    }
}

/// Every article of the list; what is unknown or listed twice is said.
async fn resolve(
    run: &mut Run<'_>,
    of: String,
    wanted: Vec<Wanted>,
) -> Result<Option<List>, StatusCode> {
    let Some((sku, name)) = actions::article(run, Item::Text(of)).await? else {
        return Ok(None);
    };
    let mut lines: Vec<Line> = Vec::new();
    let mut unknown = false;
    for (quantity, item) in wanted.into_iter().map(Wanted::parts) {
        // Every unknown one is named, so that they can be created in one go.
        let Some((part, part_name)) = actions::article(run, item).await? else {
            unknown = true;
            continue;
        };
        if part == sku {
            run.say(
                format!("{sku} cannot be a part of itself."),
                format!("{sku} kann nicht in sich selbst stecken."),
            );
            return Ok(None);
        }
        if lines.iter().any(|(listed, ..)| *listed == part) {
            run.say(
                format!("{part} is listed twice; name it once with all of it."),
                format!("{part} steht doppelt darin; nenn ihn einmal mit der ganzen Menge."),
            );
            return Ok(None);
        }
        lines.push((part, part_name, quantity));
    }
    Ok((!unknown).then_some(List { sku, name, lines }))
}

/// The versions these articles have a bill of materials in.
async fn versions(run: &mut Run<'_>, lists: &[List]) -> Result<Vec<Value>, StatusCode> {
    let mut skus: Vec<&str> = Vec::new();
    for sku in lists.iter().flat_map(|list| {
        std::iter::once(list.sku.as_str()).chain(list.lines.iter().map(|(part, ..)| part.as_str()))
    }) {
        if !skus.contains(&sku) {
            skus.push(sku);
        }
    }
    let mut known = Vec::new();
    for skus in skus.chunks(MAX_LINES) {
        let path = format!("/v1/manufacturing/bom-articles?skus={}", skus.join(","));
        let page = papers::get(run, Owner::Manufacturing, path, "bom_articles").await?;
        known.extend(page["items"].as_array().cloned().unwrap_or_default());
    }
    Ok(known)
}

fn versions_of<'a>(known: &'a [Value], sku: &str) -> &'a [Value] {
    known
        .iter()
        .find(|row| text(&row["sku"]) == Some(sku))
        .and_then(|row| row["revisions"].as_array())
        .map_or(&[], Vec::as_slice)
}

pub(super) async fn prepare(
    run: &mut Run<'_>,
    of: String,
    wanted: Vec<Wanted>,
    assemblies: Vec<(String, Vec<Wanted>)>,
) -> Result<(), StatusCode> {
    let nested = !assemblies.is_empty();
    let count = wanted.len() + assemblies.iter().map(|(_, l)| l.len()).sum::<usize>();
    if nested && count > MAX_ALL_LINES {
        run.say(
            format!("These are {count} lines; {MAX_ALL_LINES} at once can still be checked. Propose the assemblies one after the other, the innermost first."),
            format!("Das sind {count} Positionen; prüfen lassen sich {MAX_ALL_LINES} auf einmal. Schlag die Baugruppen nacheinander vor, die innerste zuerst."),
        );
        return Ok(());
    }
    let mut lists = Vec::new();
    let mut complete = true;
    for (of, wanted) in std::iter::once((of, wanted)).chain(assemblies) {
        match resolve(run, of, wanted).await? {
            Some(list) => lists.push(list),
            None => complete = false,
        }
    }
    if !complete {
        return Ok(());
    }
    let known = versions(run, &lists).await?;
    if nested {
        return structure(run, &lists, &known).await;
    }
    let Some(List { sku, name, lines }) = lists.pop() else {
        return Ok(());
    };
    if versions_of(&known, &sku)
        .iter()
        .any(|row| row["status"] == "draft")
    {
        run.say(
            format!("{sku} already has a draft bill of materials; read it with version draft and change it in Manufacturing."),
            format!("{sku} hat schon einen Stücklistenentwurf; du findest ihn in der Fertigung und änderst ihn dort."),
        );
        return Ok(());
    }
    let body: Vec<Value> = lines
        .iter()
        .map(|(part, _, amount)| {
            let mut line = match amount {
                Amount::Pieces(pieces) => json!({"sku": part, "pieces": pieces}),
                Amount::Measure(quantity) => json!({"sku": part, "quantity": quantity}),
            };
            // An assembly is built from its own list: the released one, else its draft.
            if let Some(revision) = pin(versions_of(&known, part)) {
                line["revision"] = json!(revision);
            }
            line
        })
        .collect();
    let (english, german) = named(&lines);
    run.say(
        format!("Create the draft bill of materials of {sku} {name}: {english}."),
        format!("Stücklistenentwurf für {sku} {name} anlegen: {german}."),
    );
    run.say(
        "It is not released; you do that in Manufacturing after checking it.".into(),
        "Freigegeben ist sie damit nicht; das machst du nach der Prüfung in der Fertigung.".into(),
    );
    run.prepared = Some(Prepared {
        kind: Kind::BillOfMaterials,
        path: "/v1/manufacturing/boms".into(),
        body: json!({"sku": sku, "lines": body}),
        summary: String::new(),
        details: json!({
            "article": {"sku": sku, "name": name},
            "lines": shown(&lines, &known, &[]),
        }),
    });
    Ok(())
}

/// The lines for the person who confirms, each assembly with the version it is built from.
fn shown(lines: &[Line], known: &[Value], lists: &[List]) -> Vec<Value> {
    lines
        .iter()
        .map(|(sku, name, amount)| {
            let mut line = json!({"sku": sku, "name": name, "quantity": amount.wire()});
            if !lists.iter().any(|list| list.sku == *sku)
                && let Some(revision) = pin(versions_of(known, sku))
            {
                line["revision"] = json!(revision);
            }
            line
        })
        .collect()
}

/// Why lists do not fit into one another.
#[derive(Debug, PartialEq, Eq)]
enum Unfit {
    Twice(String),
    Unused(String),
    Circle(String),
    Measured(String),
    TooBig,
}

impl Unfit {
    fn said(&self) -> (String, String) {
        match self {
            Self::Twice(sku) => (
                format!("{sku} has two lists of parts; name it once."),
                format!("{sku} hat zwei Teilelisten; nenn die Baugruppe einmal."),
            ),
            Self::Unused(sku) => (
                format!(
                    "{sku} is not used in this structure; name it in a line of the assembly it belongs to."
                ),
                format!(
                    "{sku} kommt in dieser Struktur nicht vor; nenn die Baugruppe in einer Zeile dort, wo sie eingebaut wird."
                ),
            ),
            Self::Circle(sku) => (
                format!("{sku} would contain itself."),
                format!("{sku} würde sich selbst enthalten."),
            ),
            Self::Measured(sku) => (
                format!("{sku} is an assembly and counted in whole pieces."),
                format!("{sku} ist eine Baugruppe und wird in ganzen Stück gezählt."),
            ),
            Self::TooBig => (
                format!(
                    "With every use counted the structure has more than {MAX_PARTS} parts or {MAX_DEPTH} levels. Propose the innermost assemblies first."
                ),
                format!(
                    "Mit jeder Verwendung gezählt hat die Struktur mehr als {MAX_PARTS} Teile oder {MAX_DEPTH} Ebenen. Schlag zuerst die innersten Baugruppen vor."
                ),
            ),
        }
    }
}

/// The lines of the list at the end of `path` as Manufacturing takes them, nested.
fn components(
    lists: &[List],
    known: &[Value],
    path: &mut Vec<usize>,
    used: &mut [bool],
    parts: &mut usize,
) -> Result<Vec<Value>, Unfit> {
    let Some(list) = path.last().and_then(|&index| lists.get(index)) else {
        return Ok(Vec::new());
    };
    if path.len() > MAX_DEPTH {
        return Err(Unfit::TooBig);
    }
    let mut nodes = Vec::new();
    for (sku, name, amount) in &list.lines {
        *parts += 1;
        if *parts >= MAX_PARTS {
            return Err(Unfit::TooBig);
        }
        let (quantity, unit) = match amount {
            Amount::Pieces(pieces) => (pieces.to_string(), "EA".to_owned()),
            Amount::Measure(quantity) => (quantity.value.to_string(), quantity.unit.to_string()),
        };
        let mut node = json!({"sku": sku, "name": name, "quantity": quantity, "unit": unit});
        if let Some(index) = lists.iter().position(|list| list.sku == *sku) {
            if path.contains(&index) {
                return Err(Unfit::Circle(sku.clone()));
            }
            if matches!(amount, Amount::Measure(_)) {
                return Err(Unfit::Measured(sku.clone()));
            }
            used[index] = true;
            path.push(index);
            node["components"] = components(lists, known, path, used, parts)?.into();
            path.pop();
        } else if let Some(revision) = pin(versions_of(known, sku)) {
            node["revision"] = json!(revision);
        }
        nodes.push(node);
    }
    Ok(nodes)
}

fn nested(lists: &[List], known: &[Value]) -> Result<Vec<Value>, Unfit> {
    for (index, list) in lists.iter().enumerate() {
        if lists[..index].iter().any(|other| other.sku == list.sku) {
            return Err(Unfit::Twice(list.sku.clone()));
        }
    }
    let mut used = vec![false; lists.len()];
    let nodes = components(lists, known, &mut vec![0], &mut used, &mut 0)?;
    match lists.iter().zip(used).skip(1).find(|(_, used)| !used) {
        Some((list, _)) => Err(Unfit::Unused(list.sku.clone())),
        None => Ok(nodes),
    }
}

/// Several lists that use one another, as one import. Manufacturing says before anything is
/// written which of them are new and which exist already.
async fn structure(run: &mut Run<'_>, lists: &[List], known: &[Value]) -> Result<(), StatusCode> {
    let Some(top) = lists.first() else {
        return Ok(());
    };
    let nodes = match nested(lists, known) {
        Ok(nodes) => nodes,
        Err(unfit) => {
            let (english, german) = unfit.said();
            run.say(english, german);
            return Ok(());
        }
    };
    let body = json!({"sku": top.sku, "name": top.name, "components": nodes});
    let checked = run
        .owners
        .send(
            Owner::Manufacturing,
            Method::POST,
            &format!("{IMPORT}?dry_run=true"),
            &body,
            run.scope,
            run.bearer,
        )
        .await?;
    match checked.status {
        StatusCode::OK => {}
        StatusCode::UNPROCESSABLE_ENTITY => {
            let issues = checked.body["issues"].as_array();
            let details: Vec<&str> = issues
                .into_iter()
                .flatten()
                .filter_map(|issue| text(&issue["detail"]))
                .take(5)
                .collect();
            run.say(
                format!("Not prepared: {}.", details.join("; ")),
                format!("Nicht vorbereitet: {}.", details.join("; ")),
            );
            return Ok(());
        }
        status @ (StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN) => return Err(status),
        _ => return Err(StatusCode::SERVICE_UNAVAILABLE),
    }
    let outcomes = checked.body["revisions"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    let of = |outcome: &str| -> Vec<&str> {
        outcomes
            .iter()
            .filter(|row| row["outcome"] == outcome)
            .filter_map(|row| text(&row["sku"]))
            .collect()
    };
    let worked_on = of("conflict");
    if !worked_on.is_empty() {
        let skus = worked_on.join(", ");
        run.say(
            format!("Not prepared: {skus} has a draft with other parts that somebody works on. Release or discard it in Manufacturing first."),
            format!("Nicht vorbereitet: {skus} hat einen Entwurf mit anderen Teilen, an dem jemand arbeitet. Gib ihn in der Fertigung erst frei oder verwirf ihn."),
        );
        return Ok(());
    }
    let new = of("created");
    if new.is_empty() {
        run.say(
            format!("{} has exactly this structure already.", top.sku),
            format!("{} hat genau diese Struktur schon.", top.sku),
        );
        return Ok(());
    }
    let list = new.join(", ");
    run.say(
        format!(
            "Create the draft bills of materials for {} {}: {list}.",
            top.sku, top.name
        ),
        format!(
            "Stücklistenentwürfe für {} {} anlegen: {list}.",
            top.sku, top.name
        ),
    );
    let kept: Vec<String> = outcomes
        .iter()
        .filter(|row| row["outcome"] == "unchanged")
        .filter_map(|row| text(&row["identifier"]).map(str::to_owned))
        .collect();
    if !kept.is_empty() {
        let kept = kept.join(", ");
        run.say(
            format!("These exist with the same parts and are used as they are: {kept}."),
            format!("Die gibt es mit denselben Teilen schon, sie werden so verwendet: {kept}."),
        );
    }
    // Nobody has worked on such a draft since it was proposed or imported.
    let replaced: Vec<&str> = new
        .iter()
        .copied()
        .filter(|sku| {
            versions_of(known, sku)
                .iter()
                .any(|row| row["status"] == "draft")
        })
        .collect();
    if !replaced.is_empty() {
        let replaced = replaced.join(", ");
        run.say(
            format!("The earlier draft, which nobody has changed, is replaced: {replaced}."),
            format!("Der frühere Entwurf, den niemand geändert hat, wird ersetzt: {replaced}."),
        );
    }
    run.say(
        "Nothing is released; you do that in Manufacturing after checking, the innermost first."
            .into(),
        "Freigegeben ist damit nichts; das machst du nach der Prüfung in der Fertigung, die innersten zuerst.".into(),
    );
    let assemblies: Vec<Value> = lists[1..]
        .iter()
        .map(|list| {
            let outcome = outcomes.iter().find(|row| row["sku"] == list.sku.as_str());
            json!({
                "article": list.article(),
                "exists": outcome.is_some_and(|row| row["outcome"] == "unchanged"),
                "lines": shown(&list.lines, known, lists),
            })
        })
        .collect();
    run.prepared = Some(Prepared {
        kind: Kind::BillOfMaterials,
        path: IMPORT.into(),
        body,
        summary: String::new(),
        details: json!({
            "article": top.article(),
            "lines": shown(&top.lines, known, lists),
            "assemblies": assemblies,
        }),
    });
    Ok(())
}

/// The lines in a sentence, English and German. A long list is read line by line below it, so
/// only its first lines are named, with how many there are.
fn named(lines: &[(String, String, Amount)]) -> (String, String) {
    const NAMED: usize = 5;
    let first = if lines.len() > 2 * NAMED {
        NAMED
    } else {
        lines.len()
    };
    let list = |piece: &str| -> String {
        lines[..first]
            .iter()
            .map(|(part, name, amount)| format!("{} {part} {name}", amount.said(piece)))
            .collect::<Vec<_>>()
            .join("; ")
    };
    let (mut english, mut german) = (list("pcs"), list("Stück"));
    if first < lines.len() {
        let (rest, all) = (lines.len() - first, lines.len());
        let pieces: u64 = lines
            .iter()
            .filter_map(|(.., amount)| match amount {
                Amount::Pieces(pieces) => Some(u64::from(*pieces)),
                Amount::Measure(_) => None,
            })
            .sum();
        english.push_str(&format!("; and {rest} more ({all} lines, {pieces} pcs)"));
        german.push_str(&format!(
            "; und {rest} weitere ({all} Positionen, {pieces} Stück)"
        ));
    }
    (english, german)
}

/// The version a line names of an assembly: what applies today, else the draft.
pub(super) fn pin(versions: &[Value]) -> Option<&str> {
    versions
        .iter()
        .find(|row| row["status"] == "released" && row["effective"] == true)
        .or_else(|| versions.iter().find(|row| row["status"] == "draft"))
        .and_then(|row| text(&row["revision"]))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_long_list_is_counted_in_the_sentence_not_spelled_out() {
        let lines = |count: u32| -> Vec<(String, String, Amount)> {
            (1..=count)
                .map(|line| (format!("P-{line}"), "Plate".to_owned(), Amount::Pieces(2)))
                .collect()
        };
        assert_eq!(named(&lines(2)).0, "2 pcs P-1 Plate; 2 pcs P-2 Plate");
        assert!(named(&lines(10)).1.ends_with("2 Stück P-10 Plate"));
        let german = named(&lines(100)).1;
        assert!(german.ends_with("2 Stück P-5 Plate; und 95 weitere (100 Positionen, 200 Stück)"));
    }

    #[test]
    fn assemblies_are_nested_where_they_are_used() {
        let list = |sku: &str, lines: &[(&str, u32)]| List {
            sku: sku.into(),
            name: format!("Article {sku}"),
            lines: lines
                .iter()
                .map(|(part, pieces)| {
                    (
                        (*part).to_owned(),
                        "Part".to_owned(),
                        Amount::Pieces(*pieces),
                    )
                })
                .collect(),
        };
        let known = [json!({"sku": "DRIVE", "revisions": [
            {"revision": "v1.1", "status": "released", "effective": true}]})];
        let bench = list("BENCH", &[("LEFT", 1), ("RIGHT", 1), ("DRIVE", 1)]);
        let holder = list("HOLDER", &[("BOLT", 3)]);
        let (left, right) = (
            list("LEFT", &[("HOLDER", 1)]),
            list("RIGHT", &[("HOLDER", 2)]),
        );
        let lists = [bench, left, holder, right];
        let nodes = nested(&lists, &known).unwrap();
        // The holder is one assembly, used twice.
        assert_eq!(nodes[0]["components"][0]["components"][0]["quantity"], "3");
        assert_eq!(nodes[1]["components"][0]["quantity"], "2");
        assert_eq!(nodes[1]["components"][0]["components"][0]["sku"], "BOLT");
        assert_eq!(nodes[2]["revision"], "v1.1");
        assert!(nodes[2]["components"].is_null() && nodes[0]["revision"].is_null());

        let unfit = |lists: &[List]| nested(lists, &[]).unwrap_err();
        let top = || list("BENCH", &[("LEFT", 1)]);
        assert_eq!(
            unfit(&[top(), list("OTHER", &[("BOLT", 1)])]),
            Unfit::Unused("OTHER".into())
        );
        assert_eq!(
            unfit(&[top(), list("LEFT", &[("BENCH", 1)])]),
            Unfit::Circle("BENCH".into())
        );
        let left = || list("LEFT", &[("BOLT", 1)]);
        assert_eq!(unfit(&[top(), left(), left()]), Unfit::Twice("LEFT".into()));
    }

    #[test]
    fn a_line_names_the_released_version_of_an_assembly_before_its_draft() {
        let row = |revision: &str, status: &str, effective: bool| json!({"revision": revision, "status": status, "effective": effective});
        let (old, new) = (
            row("v1.0", "released", false),
            row("v1.1", "released", true),
        );
        let draft = row("draft", "draft", false);
        assert_eq!(pin(&[old, draft.clone(), new]), Some("v1.1"));
        assert_eq!(pin(&[draft]), Some("draft"));
        assert_eq!(pin(&[]), None);
    }
}
