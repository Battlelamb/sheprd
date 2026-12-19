use crate::{
    control::protocol::tabs::MachineCapacity,
    machine::{
        Error,
        vm::{Status, check_capacity_for},
    },
};

#[test]
fn full_capacity_refuses_new_starts_but_allows_existing_guests() {
    let full = MachineCapacity::new(2);
    for status in [Status::Stopped, Status::Failed("previous failure".into())] {
        assert!(matches!(
            check_capacity_for(status, full),
            Err(Error::Capacity {
                in_use: 2,
                limit: 2
            })
        ));
    }
    for status in [Status::Starting, Status::Running, Status::Saving] {
        assert!(check_capacity_for(status, full).is_ok());
    }
    assert!(check_capacity_for(Status::Stopped, MachineCapacity::new(1)).is_ok());
}

/// What the machine service says, on the only system that has it.
#[cfg(target_os = "macos")]
mod service {
    #![allow(clippy::unwrap_used)]

    use super::super::{Status, heard, service_lost, status};
    use crate::machine::Name;
    use sheprd_vm::protocol;

    fn told(name: &str, revision: u64, state: protocol::State) -> protocol::Machine {
        protocol::Machine {
            name: name.to_owned(),
            guest: protocol::Guest::Macos,
            fit: false,
            revision,
            state,
        }
    }

    /// The answer to a hello is read after the events that followed it.
    #[gpui::test]
    fn an_older_answer_does_not_undo_a_later_change(cx: &mut gpui::TestAppContext) {
        use protocol::State;
        let name = Name::try_from("told-late".to_owned()).unwrap();
        cx.update(|cx| {
            heard(&told("told-late", 2, State::Running), cx);
            heard(&told("told-late", 1, State::Starting), cx);
            assert_eq!(status(&name), Status::Running);
            heard(&told("told-late", 3, State::Stopped), cx);
            heard(&told("told-late", 2, State::Running), cx);
            assert_eq!(status(&name), Status::Stopped);
            // A service that started anew counts from the start.
            service_lost(cx);
            heard(&told("told-late", 1, State::Starting), cx);
            assert_eq!(status(&name), Status::Starting);
            service_lost(cx);
        });
    }
}
