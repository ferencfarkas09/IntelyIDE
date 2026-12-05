//! What the designer and the review screen receive: the engine's issues together with their message and the steps and edges they
//! are about (`Issue::node_ids` / `edge_ids`), so the UI can point at them, and the derived stages of the loop.

use intely_loops::{
    derive_stages, review_import, ImportReview, Issue, LoopDef, LoopSummary, Report, Severity,
    Stage,
};
use serde::Serialize;

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct IssueView {
    /// The issue itself, with its `code` and fields (`{"code": "deadEnd", "node": "build"}`).
    pub issue: Issue,
    /// The engine's own (English) sentence.
    pub message: String,
    pub node_ids: Vec<String>,
    pub edge_ids: Vec<String>,
    pub severity: &'static str,
}

pub fn view_issue(i: &Issue) -> IssueView {
    IssueView {
        message: i.to_string(),
        node_ids: i.node_ids(),
        edge_ids: i.edge_ids(),
        severity: if i.severity() == Severity::Error {
            "error"
        } else {
            "warning"
        },
        issue: i.clone(),
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ReportView {
    pub errors: Vec<IssueView>,
    pub warnings: Vec<IssueView>,
    /// The loop is valid, so it can be saved and started.
    pub ok: bool,
    /// The stages of the run view (`None` while the forward edges contain a cycle).
    pub stages: Option<Vec<Stage>>,
}

pub fn view_report(def: &LoopDef, r: &Report) -> ReportView {
    ReportView {
        errors: r.errors.iter().map(view_issue).collect(),
        warnings: r.warnings.iter().map(view_issue).collect(),
        ok: r.ok(),
        stages: derive_stages(def),
    }
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ReviewView {
    pub parse_error: Option<String>,
    pub report: ReportView,
    pub summary: Option<LoopSummary>,
    pub def: Option<LoopDef>,
    pub can_save: bool,
}

pub fn view_review(r: ImportReview) -> ReviewView {
    let report = match &r.def {
        Some(d) => view_report(d, &r.report),
        None => ReportView {
            errors: r.report.errors.iter().map(view_issue).collect(),
            warnings: r.report.warnings.iter().map(view_issue).collect(),
            ok: r.report.ok(),
            stages: None,
        },
    };
    ReviewView {
        parse_error: r.parse_error,
        report,
        summary: r.summary,
        def: r.def,
        can_save: r.can_save,
    }
}

pub fn review(text: &str) -> ReviewView {
    view_review(review_import(text))
}

#[cfg(test)]
mod tests {
    use super::*;
    use intely_loops::testkit;

    #[test]
    fn an_issue_carries_its_code_message_and_the_ids_it_points_at() {
        let mut d = testkit::simple();
        d.nodes.push(testkit::script("orphan"));
        let r = intely_loops::validate(&d);
        let v = view_report(&d, &r);
        assert!(!v.ok);
        let bad = v
            .errors
            .iter()
            .find(|i| i.node_ids.contains(&"orphan".to_string()))
            .expect("an issue about orphan");
        assert!(!bad.message.is_empty());
        let json = serde_json::to_value(bad).unwrap();
        assert!(json["issue"]["code"].is_string());
        assert_eq!(json["severity"], "error");
    }

    #[test]
    fn a_valid_loop_has_stages() {
        let d = testkit::simple();
        let v = view_report(&d, &intely_loops::validate(&d));
        assert!(v.ok, "{:?}", v.errors);
        assert!(v.stages.is_some_and(|s| !s.is_empty()));
    }

    #[test]
    fn a_text_that_is_not_a_loop_is_a_parse_error() {
        let v = review("{ nope");
        assert!(v.parse_error.is_some() && !v.can_save && v.def.is_none());
    }
}
