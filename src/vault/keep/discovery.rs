//! Two in-memory publisher windows. A lead is only an input for a pinned review.
use crate::{
    Config, Error, Result,
    http::Http,
    hub_discovery::{DiscoveryQuery, DiscoverySort, chronological_window},
    validation::normalize_repo,
};
use std::collections::BTreeMap;
use url::Url;

#[derive(Debug, PartialEq, Eq)]
pub(super) struct Lead {
    pub repo: String,
    pub revision: String,
    pub task: Option<String>,
}

pub(super) fn discover(config: &Config, author: &str, limit: u32) -> Result<Vec<Lead>> {
    let origin = Url::parse("https://huggingface.co")
        .map_err(|err| Error::new("invalid_url", err.to_string()))?;
    discover_at(&Http::routed(config.proxy())?, &origin, author, limit)
}

fn discover_at(http: &Http, origin: &Url, author: &str, limit: u32) -> Result<Vec<Lead>> {
    let probe = format!("{author}/model");
    if normalize_repo(&probe).as_deref().ok() != Some(probe.as_str()) {
        return Err(Error::new(
            "invalid_discovery_query",
            "Choose one exact publisher name without a URL or repository path.",
        ));
    }
    let query = DiscoveryQuery {
        author: Some(author.to_owned()),
        search: None,
        filter: None,
        limit,
        max_pages: 1,
    };
    // Preserve first appearance, including within a page. A restricted or
    // ambiguous observation vetoes all other sightings of that repository.
    let mut positions = BTreeMap::new();
    let mut leads = Vec::new();
    for sort in [DiscoverySort::Created, DiscoverySort::Modified] {
        for row in chronological_window(http, origin, &query, sort)? {
            let key = row.repo_id.to_ascii_lowercase();
            let public = !row.private
                && !row.gated
                && row
                    .repo_id
                    .split_once('/')
                    .is_some_and(|(owner, _)| owner == author);
            let lead = row.commit.filter(|_| public).map(|revision| Lead {
                repo: row.repo_id,
                revision,
                task: row.pipeline_tag,
            });
            let index = *positions.entry(key).or_insert(leads.len());
            if index == leads.len() {
                leads.push(lead);
            } else if leads[index] != lead {
                leads[index] = None;
            }
        }
    }
    Ok(leads.into_iter().flatten().collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fixture::{Server, response};
    use serde_json::{Value, json};

    fn row(repo: &str) -> Value {
        json!({
            "id": repo,
            "sha": "a".repeat(40),
            "private": false,
            "gated": false,
            "pipeline_tag": "text-generation",
        })
    }

    fn page(rows: &[Value]) -> Vec<u8> {
        response(
            200,
            "Link: </api/models?cursor=next>; rel=\"next\"\r\n",
            &serde_json::to_vec(rows).unwrap(),
        )
    }

    fn scan(replies: Vec<Vec<u8>>, limit: u32) -> (Result<Vec<Lead>>, Vec<String>) {
        let server = Server::new(replies);
        let http = Http::fixture(&server.origin);
        let origin = Url::parse(&server.origin).unwrap();
        let result = discover_at(&http, &origin, "Owner", limit);
        (result, server.finish())
    }

    #[test]
    fn windows_are_bounded_and_keep_publisher_order_and_exact_pins() {
        let mut untagged = row("Owner/new");
        untagged["pipeline_tag"] = Value::Null;
        let (result, requests) = scan(
            vec![
                page(&[
                    row("Owner/z"),
                    untagged,
                    row("owner/wrong"),
                    row("Owner2/other"),
                ]),
                page(&[row("Owner/z"), row("Owner/a")]),
            ],
            4,
        );
        assert!(requests[0].contains("author=Owner&limit=4&sort=createdAt&direction=-1"));
        assert!(requests[1].contains("author=Owner&limit=4&sort=lastModified&direction=-1"));
        let leads = result.unwrap();
        assert_eq!(
            leads.iter().map(|l| l.repo.as_str()).collect::<Vec<_>>(),
            ["Owner/z", "Owner/new", "Owner/a"]
        );
        assert_eq!(leads[0].task.as_deref(), Some("text-generation"));
        assert_eq!(leads[1].task, None);
        assert!(leads.iter().all(|l| l.revision == "a".repeat(40)));
    }

    #[test]
    fn conflicting_access_task_case_or_revision_excludes_the_entire_repo() {
        for (field, value) in [
            ("private", json!(true)),
            ("gated", json!("manual")),
            ("sha", json!("b".repeat(40))),
            ("sha", json!("main")),
            ("pipeline_tag", json!("translation")),
            ("id", json!("Owner/Model")),
        ] {
            let mut bad = row("Owner/model");
            bad[field] = value;
            let (result, _) = scan(
                vec![
                    page(&[row("Owner/model"), bad, row("Owner/model")]),
                    page(&[row("Owner/model"), row("Owner/ok")]),
                ],
                3,
            );
            let leads = result.unwrap();
            assert_eq!(leads.len(), 1);
            assert_eq!(leads[0].repo, "Owner/ok");
        }
        let mut blocked = row("Owner/model");
        blocked["gated"] = json!("auto");
        let (result, _) = scan(vec![page(&[blocked]), page(&[row("Owner/model")])], 1);
        assert!(result.unwrap().is_empty());
    }

    #[test]
    fn no_partial_result_after_excess_rows_or_interrupted_second_window() {
        let (over, _) = scan(vec![page(&[row("Owner/model"), row("Owner/model")])], 1);
        assert_eq!(over.unwrap_err().code, "invalid_discovery_response");
        let (limited, _) = scan(
            vec![
                page(&[row("Owner/model")]),
                response(429, "Retry-After: 60\r\n", b""),
            ],
            1,
        );
        let err = limited.unwrap_err();
        assert_eq!(err.code, "source_rate_limited");
        assert_eq!(err.retry_after_seconds, Some(60));
    }

    #[test]
    fn invalid_author_or_limit_never_reaches_the_publisher() {
        let server = Server::new(vec![]);
        let http = Http::fixture(&server.origin);
        let origin = Url::parse(&server.origin).unwrap();
        for (author, limit) in [
            ("Owner/repo", 1),
            ("https://huggingface.co/Owner", 1),
            (" Owner", 1),
            ("Owner", 0),
            ("Owner", 101),
        ] {
            assert_eq!(
                discover_at(&http, &origin, author, limit).unwrap_err().code,
                "invalid_discovery_query"
            );
        }
        assert!(server.finish().is_empty());
    }
}
