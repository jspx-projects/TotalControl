//! Apply a captured served state as a scene and restore it.
//!
//! The capture is local only. Point `SCENE_BLOB` at a served-state blob and
//! run:
//!
//! ```text
//! SCENE_BLOB=<capture.bin> cargo test -p totalcontrol-server --test scene_apply -- --ignored --nocapture
//! ```

use totalcontrol_core::mock::MockDevice;
use totalcontrol_server::backend::Backend;
use totalcontrol_server::core_backend::{ApplyStatus, CoreBackend};
use totalcontrol_server::record::{
    decode_records, f32_value, value_f32, SEQUENCE_KEY, SESSION_ID_KEY,
};
use totalcontrol_server::state_map::channel_key;

fn served(backend: &CoreBackend<MockDevice>) -> std::collections::BTreeMap<[u8; 4], f32> {
    decode_records(&backend.blob())
        .into_iter()
        .filter(|(key, _)| *key != SEQUENCE_KEY && *key != SESSION_ID_KEY)
        .map(|(key, value)| (key, value_f32(&value)))
        .collect()
}

#[test]
#[ignore = "needs SCENE_BLOB pointing at a captured served state"]
fn a_captured_scene_applies_changes_and_restores() {
    let path = std::env::var("SCENE_BLOB").expect("set SCENE_BLOB");
    let blob = std::fs::read(path).expect("read the scene blob");
    let mut backend = CoreBackend::new(MockDevice::open_ucx().expect("mock opens"));
    backend.load_live_state(&blob).expect("restore the live state");

    // The typed scene is the live-state projection.  The first apply
    // canonicalises a legacy captured state; the second apply is a no-op.
    let scene = backend.persist_live_state();
    let first = backend.apply_scene(&scene).expect("apply the scene");
    assert_eq!(first.status, ApplyStatus::Complete);
    let normalized = served(&backend);

    // Change one channel mute, then restore the scene.
    let mute = channel_key(0, 0, 0x0002, 0);
    let current = normalized.get(&mute).copied().unwrap_or(0.0);
    backend.apply(&[(mute, f32_value(if current >= 0.5 { 0.0 } else { 1.0 }))]);
    let toggled = served(&backend);
    assert_ne!(toggled.get(&mute), normalized.get(&mute));

    let restored = backend.apply_scene(&scene).expect("restore the scene");
    assert_eq!(restored.status, ApplyStatus::Complete);
    let after = served(&backend);
    assert_eq!(after.len(), normalized.len());
    for (key, value) in &normalized {
        let actual = after.get(key).copied().expect("scene restore key");
        assert!(
            *value == actual || (value.is_nan() && actual.is_nan()),
            "scene restore key {:02x?}: {value} -> {actual}",
            key
        );
    }
}
