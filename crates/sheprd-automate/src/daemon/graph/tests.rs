use super::*;

#[test]
fn held_tasks_do_not_starve_other_branches_or_burst_past_admission() {
    #[derive(Default)]
    struct Fake(Vec<String>);
    impl TaskExecutor for Fake {
        fn try_dispatch(&mut self, task: &Ready) -> bool {
            self.0.push(task.name.clone());
            task.name != "held"
        }
    }
    let mut fake = Fake::default();
    let tasks = ["held", "next", "later"].map(|name| Ready {
        graph: "g".into(),
        name: name.into(),
        path: name.into(),
        hash: "hash".into(),
    });
    dispatch_ready(&mut fake, &tasks);
    assert_eq!(fake.0, ["held", "next"]);
}
