//! Names for machines and images, checked as the person types them.

/// The longest name the broker takes.
const MAX_BYTES: usize = 64;

/// Why `name` cannot be used, or `None` when it can. An empty name is only
/// unfinished, so it has no message.
pub fn problem<'a>(name: &str, taken: impl IntoIterator<Item = &'a str>) -> Option<&'static str> {
    if name.is_empty() {
        return None;
    }
    if !name.starts_with(|first: char| first.is_ascii_alphanumeric()) {
        return Some("Start with a letter or a digit.");
    }
    if !name
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_'))
    {
        return Some("Use letters, digits, - and _ only.");
    }
    if name.len() > MAX_BYTES {
        return Some("That name is too long.");
    }
    // Names are folders, on a disk that ignores case.
    taken
        .into_iter()
        .any(|other| other.eq_ignore_ascii_case(name))
        .then_some("That name is taken.")
}

/// `base` when nothing has it, else `base-2`, `base-3`, and on.
pub fn free(base: &str, taken: &[&str]) -> String {
    let is_free = |name: &str| problem(name, taken.iter().copied()).is_none();
    if is_free(base) {
        return base.to_owned();
    }
    // `dev-2` leads to `dev-3`, not `dev-2-2`.
    let stem = match base.rsplit_once('-') {
        Some((stem, number))
            if !stem.is_empty() && number.len() < 3 && number.parse::<u8>().is_ok() =>
        {
            stem
        }
        _ => base,
    };
    (2..=taken.len() + 2)
        .map(|number| format!("{stem}-{number}"))
        .find(|name| is_free(name))
        .unwrap_or_else(|| base.to_owned())
}

/// What quitting asks about: the machines called `names`, which run.
pub fn running(names: &[String]) -> String {
    let (which, are) = match names {
        [only] => (only.clone(), "is"),
        [first, second] => (format!("{first} and {second}"), "are"),
        more => (format!("{} machines", more.len()), "are"),
    };
    format!(
        "{which} {are} running. Suspended machines carry on where they were once you resume them. Machines left running keep using this Mac’s memory."
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use sheprd_machine_host::Name;

    #[test]
    fn a_name_without_a_problem_is_one_the_broker_takes() {
        let long = "a".repeat(MAX_BYTES + 1);
        for name in ["dev", "Dev_2", "7-up", "-dev", "my mac", "é", "a/b", &long] {
            assert_eq!(
                problem(name, []).is_none(),
                Name::try_from(name.to_owned()).is_ok(),
                "{name}"
            );
        }
        assert_eq!(problem("", []), None);
        assert_eq!(problem("DEV", ["dev"]), Some("That name is taken."));
    }

    #[test]
    fn quitting_names_the_machines_it_asks_about() {
        let names =
            |names: &[&str]| running(&names.iter().map(|n| (*n).into()).collect::<Vec<_>>());
        assert!(names(&["dev"]).starts_with("dev is running."));
        assert!(names(&["dev", "qa"]).starts_with("dev and qa are running."));
        assert!(names(&["a", "b", "c"]).starts_with("3 machines are running."));
    }

    #[test]
    fn a_suggested_name_counts_on() {
        assert_eq!(free("dev", &[]), "dev");
        assert_eq!(free("dev", &["dev", "dev-2"]), "dev-3");
        assert_eq!(free("dev-2", &["dev", "dev-2"]), "dev-3");
        assert_eq!(free("xcode-2027", &["xcode-2027"]), "xcode-2027-2");
    }
}
