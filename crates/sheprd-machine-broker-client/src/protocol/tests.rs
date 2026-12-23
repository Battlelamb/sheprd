#[allow(clippy::expect_used)]
mod suite {
    use super::super::*;
    use std::io::Cursor;

    #[test]
    fn owner_validation_rejects_empty_oversize_and_control_chars() {
        assert!(matches!(
            Owner::new("", "Moltis", OwnerKind::Agent),
            Err(Error::InvalidOwner(_))
        ));
        assert!(matches!(
            Owner::new("moltis", "   ", OwnerKind::Agent),
            Err(Error::InvalidOwner(_))
        ));
        assert!(matches!(
            Owner::new("moltis\n1", "Moltis", OwnerKind::Agent),
            Err(Error::InvalidOwner(_))
        ));
        let long = "a".repeat(MAX_OWNER_BYTES + 1);
        assert!(matches!(
            Owner::new(long, "Moltis", OwnerKind::Agent),
            Err(Error::InvalidOwner(_))
        ));
        let valid = Owner::new("moltis-1", "Moltis", OwnerKind::Agent).expect("valid owner");
        assert_eq!(valid.kind.priority(), 2);
        assert!(OwnerKind::Human.priority() > OwnerKind::Agent.priority());
        assert!(OwnerKind::Agent.priority() > OwnerKind::Automation.priority());
    }

    #[test]
    fn owner_context_is_optional_on_the_wire_and_holds_names_only() {
        let old = r#"{"id":"cursor-1","label":"Cursor","kind":"agent"}"#;
        let plain: Owner = serde_json::from_str(old).expect("owner without context");
        assert_eq!(plain.context, None);
        assert_eq!(serde_json::to_string(&plain).expect("json"), old);
        assert_eq!(plain.display_name(), "Cursor");

        let context = OwnerContext::new("forecast", Some("feat/week-view".into())).expect("valid");
        let owner = plain.with_context(Some(context));
        owner.validate().expect("valid owner");
        assert_eq!(owner.display_name(), "Cursor (forecast / feat/week-view)");
        let json = serde_json::to_string(&owner).expect("json");
        assert_eq!(
            serde_json::from_str::<Owner>(&json).expect("round trip"),
            owner
        );

        let long = "a".repeat(MAX_OWNER_BYTES + 1);
        for project in ["", " ", "a\nb", "/Users/me/forecast", "me\\forecast", &long] {
            assert!(OwnerContext::new(project, None).is_err(), "{project:?}");
        }
        for worktree in ["", "a\nb", "/tmp/wt", "~/wt", &long] {
            let context = OwnerContext {
                project: "forecast".into(),
                worktree: Some(worktree.to_owned()),
            };
            // What arrives on the wire skips the constructor.
            let owner = owner.clone().with_context(Some(context));
            assert!(owner.validate().is_err(), "{worktree:?}");
        }
    }

    #[test]
    fn request_and_response_frame_round_trip() {
        let request = Request::Claim {
            target: ClaimTarget::Image {
                image: "macos-dev".into(),
                name_prefix: Some("moltis".into()),
            },
            owner: Owner::new("moltis-1", "Moltis", OwnerKind::Agent).expect("owner"),
            policy: LeasePolicy::disposable(120),
        };
        let mut wire = Vec::new();
        write_frame(&mut wire, &request, MAX_REQUEST_BYTES).expect("write");
        let decoded: Request = read_frame(Cursor::new(wire), MAX_REQUEST_BYTES).expect("read");
        assert_eq!(decoded, request);

        let response = WireResponse::error(ErrorCode::Preempted, "human took over");
        let mut wire = Vec::new();
        write_frame(&mut wire, &response, MAX_RESPONSE_BYTES).expect("write");
        let decoded: WireResponse =
            read_frame(Cursor::new(wire), MAX_RESPONSE_BYTES).expect("read");
        let err = decoded.into_result().expect_err("must be error");
        assert!(err.is_preempted());
        assert_eq!(err.broker_code(), Some(ErrorCode::Preempted));
    }

    #[test]
    fn oversized_and_zero_frames_are_rejected_before_reading() {
        let huge_prefix = ((MAX_REQUEST_BYTES + 1) as u32).to_be_bytes();
        let err = read_frame::<Request>(Cursor::new(huge_prefix), MAX_REQUEST_BYTES)
            .expect_err("must reject huge prefix");
        assert!(matches!(
            err,
            Error::TooLarge {
                size,
                limit: MAX_REQUEST_BYTES
            } if size == MAX_REQUEST_BYTES + 1
        ));

        let zero_prefix = 0u32.to_be_bytes();
        let err = read_frame::<Request>(Cursor::new(zero_prefix), MAX_REQUEST_BYTES)
            .expect_err("must reject zero prefix");
        assert!(matches!(err, Error::TooLarge { size: 0, .. }));
    }

    #[test]
    fn agent_request_round_trips_inside_broker_request() {
        let request = Request::Agent {
            lease_id: LeaseId::new("lease-123"),
            request: sheprd_machine_protocol::Request::Exec {
                argv: vec!["uname".into(), "-a".into()],
                cwd: Some("~/".into()),
                timeout_ms: 10_000,
            },
        };
        let mut wire = Vec::new();
        write_frame(&mut wire, &request, MAX_REQUEST_BYTES).expect("write");
        let decoded: Request = read_frame(Cursor::new(wire), MAX_REQUEST_BYTES).expect("read");
        assert_eq!(decoded, request);
    }

    #[test]
    fn capacity_info_saturates_available_slots() {
        let cap = CapacityInfo::new(1, 1, 2);
        assert_eq!(cap.available, 0);
        let cap = CapacityInfo::new(1, 5, 2);
        assert_eq!(cap.available, 0);
        let cap = CapacityInfo::new(1, 0, 2);
        assert_eq!(cap.available, 1);
    }

    #[test]
    fn install_requests_and_progress_round_trip_and_stay_backwards_compatible() {
        let owner = Owner::new("menubar", "Menu bar", OwnerKind::Human).expect("owner");
        let create = Request::CreateLinux {
            owner: owner.clone(),
            name: None,
            image: None,
        };
        let json = serde_json::to_value(&create).expect("encode");
        assert_eq!(json["op"], "create_linux");
        assert!(json.get("name").is_none());
        assert_eq!(
            serde_json::from_value::<Request>(json).expect("decode"),
            create
        );
        let cancel: Request = serde_json::from_value(serde_json::json!({
            "op": "cancel_install",
            "owner": owner,
        }))
        .expect("decode cancel");
        assert!(matches!(cancel, Request::CancelInstall { .. }));

        let install = InstallInfo {
            machine: "ubuntu".into(),
            image: DEFAULT_LINUX_IMAGE.into(),
            phase: InstallPhase::Downloading {
                done_bytes: 5,
                total_bytes: 10,
            },
            percent: None,
        };
        assert!(install.running());
        assert!(!install.is_macos());
        // The percentage came later, so older brokers leave it out.
        assert!(
            !serde_json::to_string(&install)
                .expect("encode")
                .contains("percent")
        );
        let reply = WireResponse::ok(Reply::Install {
            install: Some(install.clone()),
        });
        let text = serde_json::to_string(&reply).expect("encode reply");
        assert!(text.contains(r#""kind":"downloading""#));
        assert_eq!(
            serde_json::from_str::<WireResponse>(&text).expect("decode reply"),
            reply
        );
        let failed = InstallInfo {
            phase: InstallPhase::Failed {
                message: "offline".into(),
            },
            ..install
        };
        assert!(!failed.running());

        // A status from an older broker, without `install`, still decodes.
        let old = serde_json::json!({
            "status": "ok",
            "reply": "status",
            "machines": [],
            "images": [],
            "capacity": { "in_use": 0, "other_vms": 0, "limit": 2, "available": 2 },
        });
        let WireResponse::Ok {
            reply: Reply::Status { install, .. },
        } = serde_json::from_value(old).expect("old status")
        else {
            panic!("expected status");
        };
        assert!(install.is_none());
    }

    #[test]
    fn settings_read_with_fields_missing_and_change_one_at_a_time() {
        let partly: BrokerSettings =
            serde_json::from_value(serde_json::json!({ "agents": { "power": false } }))
                .expect("decode");
        assert!(!partly.agents.power && partly.agents.run_commands);
        assert_eq!(partly.on_quit, OnQuit::LeaveRunning);

        let request = Request::UpdateSettings {
            owner: Owner::new("ui", "UI", OwnerKind::Human).expect("owner"),
            change: SettingsChange::KeepSlot { kept: true },
        };
        let json = serde_json::to_value(&request).expect("encode");
        assert_eq!(json["change"]["setting"], "keep_slot");
        assert_eq!(
            serde_json::from_value::<Request>(json).expect("decode"),
            request
        );
        let reply = WireResponse::ok(Reply::BrokerSettings {
            settings: partly.changed(SettingsChange::KeepSlot { kept: true }),
            problem: None,
        });
        let text = serde_json::to_string(&reply).expect("encode reply");
        assert_eq!(
            serde_json::from_str::<WireResponse>(&text).expect("decode reply"),
            reply
        );
    }
}
