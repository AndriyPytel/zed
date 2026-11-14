use crate::schema::{self, Describe, Field};
use crate::soql::{Context, Position};
use anyhow::Result;
use std::path::Path;

#[derive(Clone, Debug, PartialEq)]
pub struct Item {
    pub name: String,
    pub detail: String,
    pub insert: String,
    pub kind: ItemKind,
    pub sort: String,
    pub retrigger: bool,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum ItemKind {
    Field,
    Relationship,
    Keyword,
    Operator,
    Function,
    Object,
    Value,
}

const FUNCTIONS: &[&str] = &[
    "COUNT()", "COUNT(", "COUNT_DISTINCT(", "SUM(", "AVG(", "MIN(", "MAX(", "toLabel(", "FORMAT(",
    "convertCurrency(", "CALENDAR_YEAR(", "CALENDAR_MONTH(", "DAY_ONLY(", "FISCAL_YEAR(",
];
const DATE_LITERALS: &[&str] = &[
    "TODAY", "YESTERDAY", "TOMORROW", "THIS_WEEK", "LAST_WEEK", "NEXT_WEEK", "THIS_MONTH",
    "LAST_MONTH", "NEXT_MONTH", "THIS_QUARTER", "LAST_QUARTER", "NEXT_QUARTER", "THIS_YEAR",
    "LAST_YEAR", "NEXT_YEAR", "LAST_90_DAYS", "NEXT_90_DAYS", "LAST_N_DAYS:", "NEXT_N_DAYS:",
    "LAST_N_MONTHS:", "NEXT_N_MONTHS:",
];

fn keyword(word: &str, group: usize) -> Item {
    let more = !matches!(word, "ASC" | "DESC" | "NULLS FIRST" | "NULLS LAST");
    Item {
        name: word.to_string(),
        detail: String::new(),
        insert: format!("{word} "),
        kind: ItemKind::Keyword,
        sort: format!("{group}_{word}"),
        retrigger: more,
    }
}

fn field_item(field: &Field) -> Item {
    Item {
        name: field.name.clone(),
        detail: format!("{}  {}", field.kind, field.label),
        insert: field.name.clone(),
        kind: ItemKind::Field,
        sort: format!("1_{}", field.name.to_ascii_lowercase()),
        retrigger: false,
    }
}

fn relationship_item(field: &Field) -> Option<Item> {
    let name = field.relationship.as_ref()?;
    Some(Item {
        name: format!("{name}."),
        detail: format!("-> {}", field.reference_to.join(" | ")),
        insert: format!("{name}."),
        kind: ItemKind::Relationship,
        sort: format!("2_{}", name.to_ascii_lowercase()),
        retrigger: true,
    })
}

fn field_items(describe: &Describe, filterable: bool, with_relationships: bool) -> Vec<Item> {
    let mut items = Vec::new();
    for field in describe.fields.iter().filter(|f| !filterable || f.filterable) {
        items.push(field_item(field));
        if with_relationships {
            items.extend(relationship_item(field));
        }
    }
    items
}

pub fn operators_for(kind: &str) -> Vec<&'static str> {
    match kind {
        "boolean" => vec!["=", "!="],
        "id" | "reference" => vec!["=", "!=", "IN", "NOT IN"],
        "picklist" => vec!["=", "!=", "IN", "NOT IN"],
        "multipicklist" => vec!["INCLUDES", "EXCLUDES", "=", "!="],
        "string" | "textarea" | "email" | "phone" | "url" => {
            vec!["=", "!=", "LIKE", "IN", "NOT IN", "<", ">", "<=", ">="]
        }
        _ => vec!["=", "!=", "<", "<=", ">", ">=", "IN", "NOT IN"],
    }
}

fn operator_item(op: &str, index: usize) -> Item {
    let opens_list = matches!(op, "IN" | "NOT IN" | "INCLUDES" | "EXCLUDES");
    Item {
        name: op.to_string(),
        detail: String::new(),
        insert: if opens_list { format!("{op} (") } else { format!("{op} ") },
        kind: ItemKind::Operator,
        sort: format!("{index:02}"),
        retrigger: true,
    }
}

pub fn value_items(field: Option<&Field>) -> Vec<Item> {
    let mut items = Vec::new();
    let mut push = |text: String, group: usize| {
        items.push(Item {
            name: text.clone(),
            detail: String::new(),
            insert: text.clone(),
            kind: ItemKind::Value,
            sort: format!("{group}_{text}"),
            retrigger: false,
        })
    };
    let kind = field.map_or("", |f| f.kind.as_str());
    for value in field.into_iter().flat_map(|f| &f.picklist) {
        push(format!("'{}'", value.replace('\'', "\\'")), 1);
    }
    match kind {
        "boolean" => {
            push("TRUE".into(), 1);
            push("FALSE".into(), 1);
        }
        "date" | "datetime" => DATE_LITERALS.iter().for_each(|d| push(d.to_string(), 1)),
        _ => {}
    }
    push("NULL".into(), 3);
    items
}

async fn field_at(org: &str, object: &str, field: &[String], cwd: &Path) -> Result<Option<Field>> {
    let Some((last, path)) = field.split_last() else {
        return Ok(None);
    };
    let describe = schema::resolve_path(org, object, path, cwd).await?;
    Ok(describe.field(last).cloned())
}

async fn resolve_object(org: &str, context: &Context, cwd: &Path) -> Result<String> {
    let object = context.object.clone().ok_or_else(|| anyhow::anyhow!("no FROM object"))?;
    if let Some(outer) = &context.outer_object {
        let parent = schema::describe(org, outer, cwd).await?;
        if let Some(child) = parent.child(&object) {
            return Ok(child.to_string());
        }
    }
    Ok(object)
}

fn function_items() -> impl Iterator<Item = Item> {
    FUNCTIONS.iter().map(|f| Item {
        name: f.to_string(),
        detail: "function".into(),
        insert: f.to_string(),
        kind: ItemKind::Function,
        sort: format!("3_{}", f.to_ascii_lowercase()),
        retrigger: f.ends_with('(') && !f.ends_with("()"),
    })
}

fn select_list_without_from() -> Vec<Item> {
    [keyword("FROM", 0), keyword("TYPEOF", 5)].into_iter().chain(function_items()).collect()
}

pub async fn soql_items(context: &Context, typed: &str, org: &str, cwd: &Path) -> Result<Vec<Item>> {
    let keywords = |words: &[&str]| words.iter().enumerate().map(|(i, w)| keyword(w, i)).collect::<Vec<_>>();
    match &context.position {
        Position::Keywords(words) => Ok(keywords(words)),
        Position::Statement => Ok(keywords(&["SELECT", "FIND"])),
        Position::SelectList if context.object.is_none() => {
            Ok(select_list_without_from())
        }
        Position::Fields { .. } if context.object.is_none() => Ok(Vec::new()),
        Position::Nothing | Position::Bind => Ok(Vec::new()),
        Position::Objects => {
            let mut items = Vec::new();
            if let Some(outer) = &context.outer_object {
                let parent = schema::describe(org, outer, cwd).await?;
                items.extend(parent.children.iter().map(|(rel, object)| Item {
                    name: rel.clone(),
                    detail: object.clone(),
                    insert: rel.clone(),
                    kind: ItemKind::Object,
                    sort: format!("1_{}", rel.to_ascii_lowercase()),
                    retrigger: false,
                }));
            } else {
                items.extend(schema::objects(org, cwd).await?.iter().map(|name| Item {
                    name: name.clone(),
                    detail: String::new(),
                    insert: name.clone(),
                    kind: ItemKind::Object,
                    sort: format!("1_{}", name.to_ascii_lowercase()),
                    retrigger: false,
                }));
            }
            Ok(items)
        }
        Position::SelectList | Position::Fields { .. } => {
            let filterable = matches!(context.position, Position::Fields { filterable: true });
            let object = resolve_object(org, context, cwd).await?;
            let describe = schema::resolve_path(org, &object, &context.path, cwd).await?;
            let mut items = field_items(&describe, filterable, true);
            if filterable && context.path.is_empty() {
                items.push(keyword("NOT", 5));
            }
            if context.position == Position::SelectList && context.path.is_empty() {
                items.push(keyword("TYPEOF", 5));
                if context.outer_object.is_none() {
                    items.push(Item { insert: "(SELECT ".into(), ..keyword("(SELECT", 5) });
                    if !typed.is_empty() {
                        let parent = schema::describe(org, &object, cwd).await?;
                        items.extend(parent.children.iter().map(|(rel, _)| Item {
                            name: rel.clone(),
                            detail: "subquery".into(),
                            insert: format!("(SELECT Id FROM {rel})"),
                            kind: ItemKind::Relationship,
                            sort: format!("4_{}", rel.to_ascii_lowercase()),
                            retrigger: false,
                        }));
                    }
                }
            }
            if context.position == Position::SelectList {
                items.extend(function_items());
            }
            Ok(items)
        }
        Position::Operators { field } => {
            let object = resolve_object(org, context, cwd).await?;
            let kind = field_at(org, &object, field, cwd).await.ok().flatten().map(|f| f.kind).unwrap_or_default();
            Ok(operators_for(&kind).into_iter().enumerate().map(|(i, op)| operator_item(op, i)).collect())
        }
        Position::Values { field } => {
            let object = resolve_object(org, context, cwd).await?;
            let field = field_at(org, &object, field, cwd).await.ok().flatten();
            Ok(value_items(field.as_ref()))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn picklist_values_come_first_and_are_quoted() {
        let field = Field {
            name: "Type".into(),
            kind: "picklist".into(),
            picklist: vec!["Prospect".into(), "O'Neil".into()],
            ..Default::default()
        };
        let items = value_items(Some(&field));
        assert_eq!(items[0].insert, "'Prospect'");
        assert_eq!(items[1].insert, "'O\\'Neil'");
        assert_eq!(items.last().unwrap().insert, "NULL");
    }

    #[test]
    fn relationship_item_continues_with_fields_of_the_target() {
        let field = Field {
            name: "OwnerId".into(),
            relationship: Some("Owner".into()),
            reference_to: vec!["User".into()],
            ..Default::default()
        };
        let item = relationship_item(&field).unwrap();
        assert_eq!(item.insert, "Owner.");
        assert!(item.retrigger);
    }

    fn names_at(position: Position, object: Option<&str>) -> Vec<String> {
        let context = Context {
            position,
            object: object.map(str::to_string),
            outer_object: None,
            path: Vec::new(),
            prefix: 0..0,
        };
        let items = smol::block_on(soql_items(&context, "", "no-such-org", Path::new("."))).unwrap();
        items.into_iter().map(|item| item.name).collect()
    }

    #[test]
    fn statement_start_offers_select_and_find() {
        assert_eq!(names_at(Position::Statement, None), vec!["SELECT", "FIND"]);
    }

    #[test]
    fn select_list_without_from_offers_keywords_and_functions_not_fields() {
        let names = names_at(Position::SelectList, None);
        assert!(names.contains(&"FROM".to_string()));
        assert!(names.contains(&"COUNT()".to_string()));
        assert!(names.contains(&"TYPEOF".to_string()));
    }

    #[test]
    fn fields_without_from_offer_nothing() {
        assert!(names_at(Position::Fields { filterable: true }, None).is_empty());
    }

    #[test]
    fn list_operators_open_a_parenthesis() {
        assert_eq!(operator_item("IN", 0).insert, "IN (");
        assert_eq!(operator_item("=", 0).insert, "= ");
    }

    #[test]
    fn operators_follow_field_type() {
        assert_eq!(operators_for("boolean"), vec!["=", "!="]);
        assert!(operators_for("string").contains(&"LIKE"));
        assert!(!operators_for("double").contains(&"LIKE"));
    }
}
