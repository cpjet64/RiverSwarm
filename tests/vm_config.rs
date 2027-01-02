use riverswarm::vm::{Acceleration, Config, State};

fn baseline() -> Config {
    Config {
        name: "Lab".into(),
        cpus: 1,
        memory_mib: 128,
        disk_mib: 64,
        accel: Acceleration::Native,
    }
}

#[test]
fn vm_limits_are_inclusive_and_do_not_wrap() {
    assert!(baseline().validate().is_ok());
    assert!(
        Config {
            name: "🌱".repeat(64),
            cpus: 64,
            memory_mib: 262144,
            disk_mib: 1048576,
            ..baseline()
        }
        .validate()
        .is_ok()
    );
    for name in ["", "  ", "ab\n", "\0", &"🌱".repeat(65)] {
        assert!(
            Config {
                name: name.into(),
                ..baseline()
            }
            .validate()
            .is_err()
        );
    }
    for cpus in [0, 65, u8::MAX] {
        assert!(Config { cpus, ..baseline() }.validate().is_err());
    }
    for memory_mib in [0, 127, 262145, u32::MAX] {
        assert!(
            Config {
                memory_mib,
                ..baseline()
            }
            .validate()
            .is_err()
        );
    }
    for disk_mib in [0, 63, 1048577, u64::MAX] {
        assert!(
            Config {
                disk_mib,
                ..baseline()
            }
            .validate()
            .is_err()
        );
    }
}

#[test]
fn public_states_and_acceleration_are_distinct() {
    for (state, active) in [
        (State::Stopped, false),
        (State::Starting, true),
        (State::Running, true),
        (State::Stopping, true),
        (State::Failed, false),
    ] {
        assert_eq!(state.active(), active);
        assert_eq!(serde_json::to_value(state).unwrap(), state.as_str());
    }
    for accel in [Acceleration::Native, Acceleration::Software] {
        assert_eq!(Acceleration::parse(accel.as_str()).unwrap(), accel);
        assert_eq!(serde_json::to_value(accel).unwrap(), accel.as_str());
    }
    assert!(Acceleration::parse("auto").is_err());
}
