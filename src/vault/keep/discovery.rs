//! Two in-memory publisher windows. A lead is only an input for a pinned review.
use super::Model;
use crate::{
    Config, Error, Result,
    http::Http,
    hub_discovery::{DiscoveryQuery, DiscoverySort, chronological_window},
    validation::normalize_repo,
};
use std::collections::{BTreeMap, VecDeque};
use url::Url;

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Lead {
    pub repo: String,
    pub revision: String,
    pub task: Option<String>,
}

// Preserve first appearance. Restricted or conflicting sightings veto the
// repository, including disagreements between matches from overlapping rules.
#[derive(Default)]
pub(super) struct Observations {
    positions: BTreeMap<String, usize>,
    leads: Vec<Option<Lead>>,
}

impl Observations {
    pub(super) fn vetoed(&self, repo: &str) -> bool {
        self.positions
            .get(&repo.to_ascii_lowercase())
            .is_some_and(|&i| self.leads[i].is_none())
    }
    pub(super) fn consistent(&self, lead: &Lead) -> bool {
        self.positions
            .get(&lead.repo.to_ascii_lowercase())
            .is_some_and(|&index| self.leads[index].as_ref() == Some(lead))
    }

    fn observe(&mut self, key: String, lead: Option<Lead>) {
        let index = *self.positions.entry(key).or_insert(self.leads.len());
        if index == self.leads.len() {
            self.leads.push(lead);
        } else if self.leads[index] != lead {
            self.leads[index] = None;
        }
    }
}

pub(super) fn schedule(explicit: &[Model], matches: Vec<Lead>, started: u64) -> Vec<Model> {
    let mut observations = Observations::default();
    for lead in matches {
        observations.observe(lead.repo.to_ascii_lowercase(), Some(lead));
    }
    interleave(explicit, observations.leads.into_iter().flatten(), started)
}

// Queued pins from different dates may legitimately name different revisions.
pub(super) fn interleave(
    explicit: &[Model],
    leads: impl Iterator<Item = Lead>,
    started: u64,
) -> Vec<Model> {
    // An author gets one turn even when several rules match its models.
    let mut authors = BTreeMap::new();
    let mut queues = Vec::<VecDeque<Model>>::new();
    for lead in leads {
        if explicit
            .iter()
            .any(|m| m.repo.eq_ignore_ascii_case(&lead.repo))
        {
            continue;
        }
        let Some((author, _)) = lead.repo.split_once('/') else {
            continue;
        };
        let slot = authors
            .entry(author.to_ascii_lowercase())
            .or_insert_with(|| {
                queues.push(VecDeque::new());
                queues.len() - 1
            });
        queues[*slot].push_back(Model {
            repo: lead.repo,
            revision: Some(lead.revision),
            select: None,
        });
    }

    let mut models = explicit.to_vec();
    if !queues.is_empty() {
        // Rotate by UTC day so even a daily one-attempt pass changes hands.
        let first = (started / 86_400 % queues.len() as u64) as usize;
        queues.rotate_left(first);
        while !queues.is_empty() {
            models.extend(queues.iter_mut().filter_map(VecDeque::pop_front));
            queues.retain(|queue| !queue.is_empty());
        }
    }
    models
}

pub(super) fn discover(
    config: &Config,
    author: &str,
    limit: u32,
    pass: &mut Observations,
) -> Result<Vec<Lead>> {
    let origin = Url::parse("https://huggingface.co")
        .map_err(|err| Error::new("invalid_url", err.to_string()))?;
    discover_at(&Http::routed(config.proxy())?, &origin, author, limit, pass)
}

pub(super) fn discover_at(
    http: &Http,
    origin: &Url,
    author: &str,
    limit: u32,
    pass: &mut Observations,
) -> Result<Vec<Lead>> {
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
    let mut observations = Observations::default();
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
            // Keep vetoes even if a later page fails or a rule's task filter
            // would discard the contradictory observation.
            pass.observe(key.clone(), lead.clone());
            observations.observe(key, lead);
        }
    }
    Ok(observations.leads.into_iter().flatten().collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fixture::{Server, response};
    use serde_json::{Value, json};

    fn candidate(repo: &str) -> Lead {
        Lead {
            repo: repo.into(),
            revision: "a".repeat(40),
            task: Some("text-generation".into()),
        }
    }

    #[test]
    fn each_author_gets_a_turn_before_another_round_and_the_start_rotates_daily() {
        let names = |time| {
            let leads = ["Z/a", "Z/b", "Z/c", "Y/d", "Z/b", "Z/e", "X/f", "X/g"].map(candidate);
            schedule(&[], leads.into(), time)
                .into_iter()
                .map(|m| m.repo)
                .collect::<Vec<_>>()
        };
        assert_eq!(names(0), ["Z/a", "Y/d", "X/f", "Z/b", "X/g", "Z/c", "Z/e"]);
        assert_eq!(names(86_399), names(0));
        assert_eq!(
            names(86_400),
            ["Y/d", "X/f", "Z/a", "X/g", "Z/b", "Z/c", "Z/e"]
        );
        assert_eq!(names(2 * 86_400)[0], "X/f");
        assert_eq!(names(3 * 86_400), names(0));
    }

    #[test]
    fn explicit_selections_win_and_conflicting_matches_never_compete() {
        let explicit = [
            Model {
                repo: "Owner/one".into(),
                revision: None,
                select: Some("small.gguf".into()),
            },
            Model {
                repo: "Owner/two".into(),
                revision: Some("b".repeat(40)),
                select: None,
            },
        ];
        let mut leads = [
            "owner/One",
            "Owner/two",
            "A/chat",
            "B/new",
            "A/chat",
            "A/chat",
        ]
        .map(candidate);
        leads[4].revision = "b".repeat(40);
        let models = schedule(&explicit, leads.into(), 86_400);
        assert_eq!(
            models.iter().map(|m| m.repo.as_str()).collect::<Vec<_>>(),
            ["Owner/one", "Owner/two", "B/new"]
        );
        assert_eq!(models[0].select.as_deref(), Some("small.gguf"));
        assert_eq!(models[0].revision, None);
        assert_eq!(models[1].revision, Some("b".repeat(40)));
        assert_eq!(models[2].revision, Some("a".repeat(40)));
        assert!(models[2].select.is_none());
        assert_eq!(schedule(&explicit, vec![], u64::MAX).len(), 2);
    }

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

    #[test]
    fn later_rules_cannot_hide_a_restriction_even_when_their_second_page_fails() {
        let public = row("Owner/chat");
        let mut restricted = public.clone();
        restricted["gated"] = json!(true);
        let server = Server::new(vec![
            page(std::slice::from_ref(&public)),
            page(&[public]),
            page(&[restricted]),
            response(403, "", b"denied"),
        ]);
        let http = Http::fixture(&server.origin);
        let origin = Url::parse(&server.origin).unwrap();
        let mut pass = Observations::default();
        let first = discover_at(&http, &origin, "Owner", 1, &mut pass).unwrap();
        assert!(pass.consistent(&first[0]));
        assert!(discover_at(&http, &origin, "Owner", 2, &mut pass).is_err());
        assert!(!pass.consistent(&first[0]));
        assert_eq!(server.finish().len(), 4);
    }

    fn scan(replies: Vec<Vec<u8>>, limit: u32) -> (Result<Vec<Lead>>, Vec<String>) {
        let server = Server::new(replies);
        let http = Http::fixture(&server.origin);
        let origin = Url::parse(&server.origin).unwrap();
        let result = discover_at(&http, &origin, "Owner", limit, &mut Observations::default());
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
                discover_at(&http, &origin, author, limit, &mut Observations::default())
                    .unwrap_err()
                    .code,
                "invalid_discovery_query"
            );
        }
        assert!(server.finish().is_empty());
    }
}
