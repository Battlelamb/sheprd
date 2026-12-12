//! A host whose workspaces two keepers hold lays them out as one list, so a
//! worktree kept for Herdr 2 nests under its Herdr 1 checkout, and a drag
//! reorders that whole list: each keeper is sent the move that puts its own
//! rows in the new order, and the order is saved to interleave them by.

use super::*;
use crate::session_model::{Order, Sessions};
use crate::sidebar::reorder::keepers::Landing;
use crate::sidebar::workspaces::visible_workspace_rows;
use sheprd_session::Session;
use std::sync::Arc;

fn kept(id: &str, tree: Option<(&str, bool)>) -> Workspace {
    Workspace {
        keeper: Keeper::App,
        ..workspace(id, tree)
    }
}

/// Herdr 1 keeps `a`'s checkout and `b`; the app keeps a worktree of `a`
/// for Herdr 2, and `c`.
fn sessions() -> Sessions {
    let session = |workspaces| {
        Some(Arc::new(Session {
            workspaces,
            ..Session::default()
        }))
    };
    Sessions {
        births: Default::default(),
        order: Default::default(),
        marks: Default::default(),
        herdr_1: session(vec![
            workspace("a", Some(("repo-a", false))),
            workspace("b", None),
        ]),
        core: session(vec![
            kept("c", None),
            kept("a-tree", Some(("repo-a", true))),
        ]),
        core_answers: true,
    }
}

fn rows(workspaces: &[Workspace]) -> Vec<(&str, u8)> {
    visible_workspace_rows(workspaces, &Default::default(), &Default::default())
        .into_iter()
        .map(|(index, depth, _)| (workspaces[index].id.as_str(), depth))
        .collect()
}

/// The landing of `request`, with each keeper's own order as `live` lists it.
fn land(live: &[Workspace], request: &MoveBlock) -> Landing {
    let own = |keeper| -> Vec<String> {
        (live.iter())
            .filter(|row| row.keeper == keeper)
            .map(|row| row.id.clone())
            .collect()
    };
    Landing::of(live, request, &own(Keeper::Herdr1), &own(Keeper::App))
}

fn plan(workspaces: &[Workspace], pressed: &str) -> Option<MixedPlan> {
    MixedPlan::new(workspaces, |_| true, &Default::default(), pressed)
}

#[test]
fn a_worktree_kept_for_herdr_2_nests_under_its_herdr_1_checkout() {
    let sessions = sessions();
    let merged = sessions.merged();
    assert_eq!(
        rows(&merged.workspaces),
        [("a", 0), ("a-tree", 1), ("b", 0), ("c", 0)]
    );
}

#[test]
fn a_herdr_1_worktree_nests_under_a_kept_checkout() {
    let mut sessions = sessions();
    sessions.herdr_1 = Some(Arc::new(Session {
        workspaces: vec![
            workspace("b", None),
            workspace("c-tree", Some(("repo-c", true))),
        ],
        ..Session::default()
    }));
    sessions.core = Some(Arc::new(Session {
        workspaces: vec![kept("c", Some(("repo-c", false)))],
        ..Session::default()
    }));
    let merged = sessions.merged();
    assert_eq!(
        rows(&merged.workspaces),
        [("b", 0), ("c", 0), ("c-tree", 1)]
    );
}

/// The kept `c` lands above Herdr 1's `a` group: only the app's order and
/// the saved one change, and the list then shows it there.
#[test]
fn a_herdr_2_row_lands_among_herdr_1_rows() {
    let mut sessions = sessions();
    let merged = sessions.merged().into_owned();
    let workspaces = &merged.workspaces;
    let entries = visible_workspace_rows(workspaces, &Default::default(), &Default::default());
    let plan = plan(workspaces, "c").unwrap();
    assert_eq!(plan.len(), 3, "every top-level row, whichever keeper");
    assert_eq!(
        plan.units(&entries),
        [Some(0), Some(0), Some(1), Some(2)],
        "the kept worktree moves with its Herdr 1 checkout"
    );
    let request = plan.requests()[0].clone().unwrap();
    assert_eq!(Some(request.clone()), self::request(&["c"], Some("a")));
    let landing = land(plan.live(), &request);
    assert_eq!(landing.order, ["c", "a", "b", "a-tree"]);
    assert_eq!(landing.herdr_1, None, "Herdr 1's own order stands");
    assert_eq!(landing.app, None, "c already lists before a-tree");
    assert!(Landing::mixes(plan.live()));
    sessions.order = Order::new(landing.order.iter().map(String::as_str));
    assert_eq!(
        rows(&sessions.merged().workspaces),
        [("c", 0), ("a", 0), ("a-tree", 1), ("b", 0)]
    );
}

/// Herdr 1's `b` dropped below the kept `c` sends Herdr 1 nothing, as its
/// own rows keep their order; `a` dropped last moves within Herdr 1 too.
#[test]
fn each_keeper_is_sent_only_the_move_its_own_rows_make() {
    let sessions = sessions();
    let merged = sessions.merged();
    let plan = plan(&merged.workspaces, "b").unwrap();
    let below_c = plan.requests()[3].clone().unwrap();
    let landing = land(plan.live(), &below_c);
    assert_eq!(landing.order, ["a", "c", "a-tree", "b"]);
    assert_eq!((landing.herdr_1, landing.app), (None, None));

    let plan = self::plan(&merged.workspaces, "a").unwrap();
    let last = plan.requests()[3].clone().unwrap();
    assert_eq!(Some(last.clone()), request(&["a", "a-tree"], None));
    let landing = land(plan.live(), &last);
    assert_eq!(landing.order, ["b", "c", "a", "a-tree"]);
    assert_eq!(landing.herdr_1, request(&["a"], None));
    assert_eq!(landing.app, None, "a-tree already follows c");
}

/// A kept worktree moves among its Herdr 1 siblings, and each keeper is
/// sent its own rows' move.
#[test]
fn worktrees_of_both_keepers_reorder_among_each_other() {
    let mut sessions = sessions();
    sessions.herdr_1 = Some(Arc::new(Session {
        workspaces: vec![
            workspace("a", Some(("repo-a", false))),
            workspace("a1", Some(("repo-a", true))),
            workspace("a2", Some(("repo-a", true))),
        ],
        ..Session::default()
    }));
    sessions.core = Some(Arc::new(Session {
        workspaces: vec![kept("k1", Some(("repo-a", true)))],
        ..Session::default()
    }));
    let merged = sessions.merged();
    assert_eq!(
        rows(&merged.workspaces),
        [("a", 0), ("a1", 1), ("a2", 1), ("k1", 1)]
    );
    let plan = plan(&merged.workspaces, "k1").unwrap();
    assert_eq!(plan.len(), 3, "the three worktrees");
    let first = plan.landing("a1", false).unwrap();
    let landing = land(plan.live(), &first);
    assert_eq!(landing.order, ["a", "k1", "a1", "a2"]);
    assert_eq!((landing.herdr_1, landing.app), (None, None));
    let plan = self::plan(&merged.workspaces, "a2").unwrap();
    let landing = land(plan.live(), &plan.landing("a1", false).unwrap());
    assert_eq!(landing.order, ["a", "a2", "a1", "k1"]);
    assert_eq!(landing.herdr_1, request(&["a2"], Some("a1")));
}

/// Retained rows follow the live ones in the plan and never move.
#[test]
fn retained_rows_stay_out_of_the_drop() {
    let sessions = sessions();
    let merged = sessions.merged();
    let plan = MixedPlan::new(
        &merged.workspaces,
        |row| row.id != "b",
        &Default::default(),
        "c",
    )
    .unwrap();
    assert_eq!(
        plan.live()
            .iter()
            .map(|w| w.id.as_str())
            .collect::<Vec<_>>(),
        ["a", "c", "a-tree"]
    );
    assert!(
        MixedPlan::new(
            &merged.workspaces,
            |row| row.id != "b",
            &Default::default(),
            "b"
        )
        .is_none()
    );
}

#[test]
fn one_keepers_list_needs_no_saved_order() {
    let only = [workspace("a", None), workspace("b", None)];
    assert!(!Landing::mixes(&only));
    assert!(Landing::mixes(&[workspace("a", None), kept("k", None)]));
}

/// Herdr 1 holds `[a, x]`, `a` a worktree of the app's `main`; the app's
/// older worktree `k` takes `a`'s place, so the list reads
/// `[k, x, main, a]` though Herdr 1 still has `a` above `x`. Dropping `x`
/// above the group must still send Herdr 1 its move.
#[test]
fn a_keepers_own_order_decides_its_move_not_the_interleaved_list() {
    let at = |path: &str, tree: (&str, bool), keeper| Workspace {
        cwd: format!("/src/{path}"),
        keeper,
        ..workspace(path, Some(tree))
    };
    let sessions = Sessions {
        births: crate::session_model::Births::new(
            [("/src/a", 20), ("/src/k", 10)]
                .into_iter()
                .map(|(cwd, secs)| {
                    let at =
                        std::time::SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(secs);
                    (cwd.to_owned(), at)
                })
                .collect(),
        ),
        herdr_1: Some(Arc::new(Session {
            workspaces: vec![
                at("a", ("repo-r", true), Keeper::Herdr1),
                workspace("x", None),
            ],
            ..Session::default()
        })),
        core: Some(Arc::new(Session {
            workspaces: vec![
                at("main", ("repo-r", false), Keeper::App),
                at("k", ("repo-r", true), Keeper::App),
            ],
            ..Session::default()
        })),
        core_answers: true,
        ..Sessions::default()
    };
    let merged = sessions.merged();
    let ids: Vec<_> = merged.workspaces.iter().map(|w| w.id.as_str()).collect();
    assert_eq!(ids, ["k", "x", "main", "a"]);
    let plan = plan(&merged.workspaces, "x").unwrap();
    let above = plan.requests()[0].clone().unwrap();
    let landing = Landing::of(
        plan.live(),
        &above,
        &["a".to_owned(), "x".to_owned()],
        &["main".to_owned(), "k".to_owned()],
    );
    assert_eq!(landing.order, ["x", "k", "main", "a"]);
    assert_eq!(landing.herdr_1, request(&["x"], Some("a")));
    assert_eq!(
        landing.app,
        request(&["k", "main"], None),
        "the app keeps the order the list showed its rows in"
    );
}

/// When no one block move gives a keeper's new order, the whole list goes
/// as one block in that order.
#[test]
fn a_keeper_whose_order_one_move_cannot_make_gets_the_whole_list() {
    let live = [
        workspace("b", None),
        workspace("a", None),
        workspace("c", None),
    ];
    let current = ["c".to_owned(), "a".to_owned(), "b".to_owned()];
    let landing = Landing::of(&live, &request(&["b"], Some("a")).unwrap(), &current, &[]);
    assert_eq!(landing.herdr_1, request(&["b", "a", "c"], None));
}
