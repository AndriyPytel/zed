use crate::org::load_orgs;
use crate::sf::run_sf;
use anyhow::{Result, anyhow};
use crate::org_selector::OrgSelector;
use crate::panel_kit::working_directory;
use gpui::{App, Entity, Task, TaskExt};
use project::Project;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, PartialEq)]
pub enum Component {
    ApexClass(String),
    ApexTrigger(String),
    Lwc(String),
    CustomObject(String),
    Flow(String),
    Other(String),
}

impl Component {
    fn type_name(&self) -> &str {
        match self {
            Component::ApexClass(_) => "ApexClass",
            Component::ApexTrigger(_) => "ApexTrigger",
            Component::Lwc(_) => "LightningComponentBundle",
            Component::CustomObject(_) => "CustomObject",
            Component::Flow(_) => "Flow",
            Component::Other(kind) => kind,
        }
    }
}

pub fn component_of(path: &Path) -> Option<Component> {
    let parts: Vec<&str> = path.iter().filter_map(|part| part.to_str()).collect();
    let file = *parts.last()?;
    let stem = |suffix: &str| file.strip_suffix(suffix).map(str::to_string);
    if let Some(index) = parts.iter().rposition(|part| *part == "lwc") {
        return parts.get(index + 1).filter(|_| index + 2 < parts.len()).map(|name| Component::Lwc(name.to_string()));
    }
    if let Some(index) = parts.iter().rposition(|part| *part == "objects") {
        return parts.get(index + 1).map(|name| Component::CustomObject(name.to_string()));
    }
    if let Some(name) = stem(".cls").or_else(|| stem(".cls-meta.xml")) {
        return Some(Component::ApexClass(name));
    }
    if let Some(name) = stem(".trigger").or_else(|| stem(".trigger-meta.xml")) {
        return Some(Component::ApexTrigger(name));
    }
    if let Some(name) = stem(".flow-meta.xml") {
        return Some(Component::Flow(name));
    }
    let suffix = file.split_once('.')?.1.strip_suffix("-meta.xml")?;
    let mut kind = suffix.to_string();
    kind[..1].make_ascii_uppercase();
    Some(Component::Other(kind))
}

fn setup_path(component: &Component, id: &str) -> Option<String> {
    let page = match component {
        Component::ApexClass(_) => "ApexClasses",
        Component::ApexTrigger(_) => "ApexTriggers",
        Component::Lwc(_) => "LightningComponentBundles",
        Component::CustomObject(_) => return Some(format!("/lightning/setup/ObjectManager/{id}/Details/view")),
        Component::Flow(_) => return Some(format!("/builder_platform_interaction/flowBuilder.app?flowId={id}")),
        Component::Other(_) => return None,
    };
    Some(format!("/lightning/setup/{page}/page?address=%2F{id}"))
}

fn split_namespace(name: &str) -> (Option<&str>, &str) {
    match name.split_once("__") {
        Some((namespace, rest)) if !namespace.is_empty() && !rest.is_empty() => (Some(namespace), rest),
        _ => (None, name),
    }
}

fn tooling_query(component: &Component) -> Option<String> {
    let (object, field, name) = match component {
        Component::ApexClass(name) => ("ApexClass", "Name", name.as_str()),
        Component::ApexTrigger(name) => ("ApexTrigger", "Name", name.as_str()),
        Component::Lwc(name) => ("LightningComponentBundle", "DeveloperName", name.as_str()),
        Component::CustomObject(name) => ("CustomObject", "DeveloperName", name.strip_suffix("__c")?),
        Component::Flow(name) => ("Flow", "Definition.DeveloperName", name.as_str()),
        Component::Other(_) => return None,
    };
    let (namespace, name) = split_namespace(name);
    let namespace_field = match component {
        Component::Flow(_) => "Definition.NamespacePrefix",
        _ => "NamespacePrefix",
    };
    let namespace_filter = match namespace {
        Some(namespace) => format!(" AND {namespace_field}='{namespace}'"),
        None if matches!(component, Component::Flow(_)) => format!(" AND {namespace_field}=null"),
        None => String::new(),
    };
    let order = if matches!(component, Component::Flow(_)) { " ORDER BY VersionNumber DESC LIMIT 1" } else { "" };
    Some(format!("SELECT Id FROM {object} WHERE {field}='{}'{namespace_filter}{order}", name.replace('\'', "\\'")))
}

pub async fn org_url(username: &str, target: &[&str], cwd: &Path) -> Result<String> {
    let mut args = vec!["org", "open", "--target-org", username];
    args.extend_from_slice(target);
    args.push("--url-only");
    let result = run_sf(&args, cwd).await?;
    result["url"]
        .as_str()
        .map(str::to_string)
        .ok_or_else(|| anyhow!("sf returned no URL"))
}

fn open_url_task(url: impl std::future::Future<Output = Result<String>> + Send + 'static, cx: &mut App) -> Task<Result<()>> {
    cx.spawn(async move |cx| {
        let url = cx.background_executor().spawn(url).await?;
        cx.update(|cx| cx.open_url(&url));
        Ok(())
    })
}

pub fn open_in_org(username: String, path: String, cwd: PathBuf, cx: &mut App) -> Task<Result<()>> {
    open_url_task(async move { org_url(&username, &["--path", &path], &cwd).await }, cx)
}

pub fn open_record(org: &Entity<OrgSelector>, project: &Entity<Project>, id: &str, cx: &mut App) {
    let Some(username) = org.read(cx).selected().map(|org| org.username.clone()) else {
        return;
    };
    let cwd = working_directory(project, cx);
    open_in_org(username, format!("/{id}"), cwd, cx).detach_and_log_err(cx);
}

async fn component_url(username: &str, file: &Path, cwd: &Path) -> Result<String> {
    let file_arg = file.to_string_lossy().into_owned();
    if let Ok(url) = org_url(username, &["--source-file", &file_arg], cwd).await
        && url.contains("startURL=")
    {
        return Ok(url);
    }
    let component = component_of(file).ok_or_else(|| anyhow!("Cannot open this file in org"))?;
    let cannot_open = || anyhow!("Cannot open {} in org", component.type_name());
    let query = tooling_query(&component).ok_or_else(cannot_open)?;
    let rows = run_sf(&["data", "query", "--use-tooling-api", "--query", &query, "--target-org", username], cwd).await?;
    let id = rows["records"][0]["Id"].as_str().ok_or_else(|| anyhow!("Not on server"))?;
    let path = setup_path(&component, id).ok_or_else(cannot_open)?;
    org_url(username, &["--path", &path], cwd).await
}

pub fn open_file_in_org(file: PathBuf, cwd: PathBuf, cx: &mut App) -> Task<Result<()>> {
    open_url_task(
        async move {
            let orgs = load_orgs(&cwd).await?;
            let org = orgs
                .default
                .and_then(|index| orgs.orgs.get(index))
                .ok_or_else(|| anyhow!("No default org"))?;
            component_url(&org.username, &file, &cwd).await
        },
        cx,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn of(path: &str) -> Option<Component> {
        component_of(Path::new(path))
    }

    #[test]
    fn components_by_path() {
        assert_eq!(of("/p/force-app/main/default/classes/Foo.cls"), Some(Component::ApexClass("Foo".into())));
        assert_eq!(of("/p/classes/Foo.cls-meta.xml"), Some(Component::ApexClass("Foo".into())));
        assert_eq!(of("/p/triggers/T.trigger"), Some(Component::ApexTrigger("T".into())));
        assert_eq!(of("/p/lwc/card/card.js"), Some(Component::Lwc("card".into())));
        assert_eq!(of("/p/objects/Foo__c/fields/A__c.field-meta.xml"), Some(Component::CustomObject("Foo__c".into())));
        assert_eq!(of("/p/flows/F.flow-meta.xml"), Some(Component::Flow("F".into())));
    }

    #[test]
    fn setup_urls_and_queries() {
        let class = Component::ApexClass("Foo".into());
        assert_eq!(setup_path(&class, "01p1"), Some("/lightning/setup/ApexClasses/page?address=%2F01p1".into()));
        assert_eq!(tooling_query(&class), Some("SELECT Id FROM ApexClass WHERE Name='Foo'".into()));
        let object = Component::CustomObject("Foo__c".into());
        assert_eq!(setup_path(&object, "01I1"), Some("/lightning/setup/ObjectManager/01I1/Details/view".into()));
        assert_eq!(tooling_query(&object), Some("SELECT Id FROM CustomObject WHERE DeveloperName='Foo'".into()));
        assert_eq!(tooling_query(&Component::CustomObject("Account".into())), None);
        assert_eq!(
            tooling_query(&Component::Flow("FSL__Fix".into())),
            Some("SELECT Id FROM Flow WHERE Definition.DeveloperName='Fix' AND Definition.NamespacePrefix='FSL' ORDER BY VersionNumber DESC LIMIT 1".into())
        );
        assert_eq!(
            setup_path(&Component::Flow("F".into()), "301x"),
            Some("/builder_platform_interaction/flowBuilder.app?flowId=301x".into())
        );
    }
}
