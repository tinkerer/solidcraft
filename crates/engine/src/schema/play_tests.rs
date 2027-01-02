use solidcraft_derive::json;

use super::{
    DragParams, DriveParams, GrabParams, PlayDriven, PlayHeld, PlayPrepared, PlayReached, PlayStarted, PlayState, PlayStepped, PlayStopped,
    PrepareParams, ReachParams, StartParams, StepParams,
};
use crate::Session;
use crate::schema::tests::{assert_keys, assert_strict_keeps_todays_errors, conforms};
use crate::schema::{input_schema_for, output_schema_for};

#[test]
fn schemas_and_the_key_check_agree() {
    assert_keys(
        input_schema_for::<StartParams>(),
        &["contact_materials", "floor", "friction", "game", "gravity", "powered", "restitution", "shapes", "step"],
    );
    assert_keys(
        input_schema_for::<PrepareParams>(),
        &["contact_materials", "floor", "friction", "game", "gravity", "powered", "restitution", "shapes", "step", "work"],
    );
    assert_keys(input_schema_for::<StepParams>(), &["seconds", "steps"]);
    assert_keys(input_schema_for::<DriveParams>(), &["effort", "free", "hold", "index", "joint", "max_rate", "rate", "value"]);
    assert_keys(input_schema_for::<GrabParams>(), &["occurrence", "point", "strength"]);
    assert_keys(input_schema_for::<DragParams>(), &["to"]);
    assert_keys(input_schema_for::<ReachParams>(), &["occurrence", "point", "to"]);
}

#[test]
fn strict_keeps_todays_errors() {
    assert_strict_keeps_todays_errors(&[
        ("play.start", json!({"gravity": "down"})),
        ("play.start", json!({"shapes": "spheres"})),
        ("play.start", json!({"powered": "all"})),
        ("play.prepare", json!({"work": "all"})),
        ("play.step", json!({"steps": -1})),
        ("play.drive", json!({})),
        ("play.drive", json!({"joint": true})),
        ("play.grab", json!({"occurrence": "Block"})),
        ("play.drag", json!({})),
        ("play.reach", json!({"occurrence": "Block", "point": [0, 0], "to": [0, 0, 0]})),
        ("play.reach", json!({"occurrence": "Block"})),
    ]);
}

fn check<T: schemars::JsonSchema>(reply: &serde_json::Value) {
    let schema = output_schema_for::<T>();
    let schema = schema.as_value();
    assert!(conforms(schema, schema, reply), "{reply} doesn't match {schema}");
}

#[test]
fn replies_conform_to_their_schemas() {
    let mut s = Session::default();
    let mut run = |cmd: &str, params: serde_json::Value| s.execute(cmd, &params).unwrap_or_else(|e| panic!("{cmd}: {e}"));
    run("component.create", json!({"name": "Post", "grounded": true}));
    run("solid.box", json!({"length": 10, "width": 10, "height": 10, "corner": [-5, 20, -5]}));
    run("component.activate", json!({"component": "root"}));
    run("component.create", json!({"name": "Bar"}));
    run("solid.box", json!({"length": 100, "width": 10, "height": 10, "corner": [0, -5, -5]}));
    run(
        "joint.create",
        json!({"type": "revolute", "name": "Hinge", "flip": true, "limits": [[-90, 90]],
               "a": {"occurrence": "Post", "point": [0, 0, 0], "z": [0, 1, 0]},
               "b": {"occurrence": "Bar", "point": [0, 0, 0], "z": [0, 1, 0]}}),
    );
    check::<PlayState>(&run("play.state", json!({})));
    check::<PlayPrepared>(&run("play.prepare", json!({"powered": ["Hinge"], "work": 10})));
    check::<PlayStarted>(&run("play.start", json!({"powered": ["Hinge"]})));
    check::<PlayStepped>(&run("play.step", json!({"seconds": 0.02})));
    check::<PlayDriven>(&run("play.drive", json!({"joint": "Hinge", "value": 10})));
    check::<PlayHeld>(&run("play.grab", json!({"occurrence": "Bar", "point": [100, 0, 0]})));
    check::<PlayHeld>(&run("play.drag", json!({"to": [100, 0, 20]})));
    check::<PlayHeld>(&run("play.release", json!({})));
    check::<PlayReached>(&run("play.reach", json!({"occurrence": "Bar", "point": [100, 0, 0], "to": [80, 0, -60]})));
    check::<PlayState>(&run("play.state", json!({})));
    check::<PlayStopped>(&run("play.stop", json!({})));
}
