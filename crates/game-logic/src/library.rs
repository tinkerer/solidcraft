//! The node library: every kind of node a Logic Graph may hold, with the descriptor the editor
//! canvas draws from (title, category, pins, help) and the operation the interpreter runs.
//!
//! Node kinds are stable dotted names (`flow.branch`, `object.move`) saved in graph files; titles
//! and help are English and may be translated by the editor under [`NodeDescriptor::text_key`].
use std::collections::BTreeMap;
use std::sync::OnceLock;

use serde::Serialize;

use crate::{PinType, Value};

/// Where a node sits in the editor's palette.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Category {
    Events,
    Flow,
    Maths,
    Vectors,
    Objects,
    Input,
    Messages,
    Physics,
    Variables,
    Debug,
    /// Joints kept from CAD assemblies and animation clips.
    Animation,
}

/// The operation a node performs (one per node kind).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(crate) enum Op {
    OnStart,
    OnStep,
    OnActionPressed,
    OnKeyPressed,
    OnCollision,
    OnTrigger,
    OnMessage,
    OnTimer,
    Branch,
    Sequence,
    ForEachTagged,
    Repeat,
    Gate,
    Delay,
    DoOnce,
    Add,
    Subtract,
    Multiply,
    Divide,
    Compare,
    Clamp,
    Lerp,
    Random,
    And,
    Or,
    Not,
    Sine,
    Cosine,
    Abs,
    MakeVector,
    SplitVector,
    VecAdd,
    VecSubtract,
    VecScale,
    VecDot,
    VecCross,
    VecLength,
    VecNormalize,
    VecDistance,
    SelfObject,
    FindByName,
    FindByTag,
    IsValid,
    GetTransform,
    SetTransform,
    Move,
    Rotate,
    LookAt,
    Spawn,
    Despawn,
    GetProperty,
    SetProperty,
    ActionValue,
    SendMessage,
    ApplyImpulse,
    SetVelocity,
    DriveJoint,
    DriveVehicle,
    GetVariable,
    SetVariable,
    GetObjectVariable,
    SetObjectVariable,
    Print,
    JointGet,
    JointSet,
    JointDrive,
    JointBaked,
    ClipPlay,
    ClipStop,
    ClipSeek,
    ClipState,
}

/// One pin of a node kind.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct PinDescriptor {
    /// The stable name saved in links and pin values.
    pub name: &'static str,
    /// The English label drawn beside the pin (empty for a lone flow pin).
    pub label: &'static str,
    #[serde(rename = "type")]
    pub ty: PinType,
    /// The value an unlinked, unset input reads.
    pub default: Value,
    /// An input that must be linked or given a value (the graph does not compile otherwise).
    pub required: bool,
    /// An input that takes a value typed into the node, never a link (event names, choices).
    pub constant: bool,
    /// An object input that reads the graph's own object when left unlinked and unset.
    pub self_default: bool,
    /// For a constant text input: the values it may take.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub choices: Vec<&'static str>,
}

/// One node kind, as the editor canvas draws it.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct NodeDescriptor {
    /// The stable kind saved in graph files (`flow.branch`).
    pub kind: &'static str,
    pub title: &'static str,
    pub category: Category,
    /// One or two English sentences for the palette and the node's tooltip.
    pub help: &'static str,
    /// The key the editor may translate the title and help under (`logic.node.flow.branch`).
    pub text_key: String,
    /// Inputs: flow pins first, then data pins, each in drawing order.
    pub inputs: Vec<PinDescriptor>,
    pub outputs: Vec<PinDescriptor>,
    /// A node without flow pins: it runs whenever a node that reads it runs.
    pub pure: bool,
    /// A node that starts flow when something happens in the game.
    pub event: bool,
    #[serde(skip)]
    pub(crate) op: Op,
}

impl NodeDescriptor {
    pub fn input(&self, name: &str) -> Option<&PinDescriptor> {
        self.inputs.iter().find(|p| p.name == name)
    }

    pub fn output(&self, name: &str) -> Option<&PinDescriptor> {
        self.outputs.iter().find(|p| p.name == name)
    }

    pub(crate) fn exec_inputs(&self) -> impl Iterator<Item = &PinDescriptor> {
        self.inputs.iter().filter(|p| p.ty == PinType::Exec)
    }

    pub(crate) fn data_inputs(&self) -> impl Iterator<Item = &PinDescriptor> {
        self.inputs.iter().filter(|p| p.ty.is_data())
    }

    pub(crate) fn exec_outputs(&self) -> impl Iterator<Item = &PinDescriptor> {
        self.outputs.iter().filter(|p| p.ty == PinType::Exec)
    }

    pub(crate) fn data_outputs(&self) -> impl Iterator<Item = &PinDescriptor> {
        self.outputs.iter().filter(|p| p.ty.is_data())
    }
}

struct Builder(NodeDescriptor);

fn node(op: Op, kind: &'static str, category: Category, title: &'static str, help: &'static str) -> Builder {
    Builder(NodeDescriptor {
        kind,
        title,
        category,
        help,
        text_key: format!("logic.node.{kind}"),
        inputs: Vec::new(),
        outputs: Vec::new(),
        pure: true,
        event: false,
        op,
    })
}

fn pin(name: &'static str, label: &'static str, ty: PinType) -> PinDescriptor {
    PinDescriptor { name, label, ty, default: ty.zero(), required: false, constant: false, self_default: false, choices: Vec::new() }
}

impl Builder {
    fn flow_in(mut self, name: &'static str, label: &'static str) -> Self {
        self.0.pure = false;
        self.0.inputs.push(pin(name, label, PinType::Exec));
        self
    }

    fn flow_out(mut self, name: &'static str, label: &'static str) -> Self {
        self.0.pure = false;
        self.0.outputs.push(pin(name, label, PinType::Exec));
        self
    }

    fn event(mut self) -> Self {
        self.0.event = true;
        self.flow_out("then", "")
    }

    fn input(mut self, name: &'static str, label: &'static str, ty: PinType) -> Self {
        self.0.inputs.push(pin(name, label, ty));
        self
    }

    fn output(mut self, name: &'static str, label: &'static str, ty: PinType) -> Self {
        self.0.outputs.push(pin(name, label, ty));
        self
    }

    fn last(&mut self) -> Option<&mut PinDescriptor> {
        self.0.inputs.last_mut()
    }

    /// The last input's default value.
    fn default(mut self, v: Value) -> Self {
        if let Some(p) = self.last() {
            p.default = v;
        }
        self
    }

    fn required(mut self) -> Self {
        if let Some(p) = self.last() {
            p.required = true;
        }
        self
    }

    fn constant(mut self) -> Self {
        if let Some(p) = self.last() {
            p.constant = true;
        }
        self
    }

    fn choices(mut self, c: &[&'static str]) -> Self {
        if let Some(p) = self.last() {
            p.choices = c.to_vec();
            if let Some(first) = c.first() {
                p.default = Value::Text((*first).to_owned());
            }
        }
        self
    }

    /// An object input that defaults to the graph's own object.
    fn target(mut self) -> Self {
        let mut p = pin("object", "Object", PinType::Object);
        p.self_default = true;
        self.0.inputs.push(p);
        self
    }

    fn done(self) -> NodeDescriptor {
        self.0
    }
}

/// The comparison tests of `maths.compare`.
pub const COMPARE_TESTS: [&str; 6] = ["<", "<=", "==", "!=", ">=", ">"];
/// The spaces `object.move` and `object.rotate` work in.
pub const SPACES: [&str; 2] = ["parent", "local"];

fn build() -> Vec<NodeDescriptor> {
    use Category as C;
    use Op::*;
    use PinType::{Any, Bool, Number, Object, Text, Vector};
    let num = |n: f64| Value::Number(n);
    let binary = |op, kind, title, help| {
        node(op, kind, C::Maths, title, help).input("a", "A", Number).input("b", "B", Number).output("result", "", Number).done()
    };
    let vec2 = |op, kind, title, help| {
        node(op, kind, C::Vectors, title, help).input("a", "A", Vector).input("b", "B", Vector).output("result", "", Vector).done()
    };
    vec![
        // events
        node(OnStart, "event.start", C::Events, "When the game starts", "Runs once, when this object starts playing (at the start of the scene or when it is spawned).").event().done(),
        node(OnStep, "event.step", C::Events, "Every step", "Runs every simulation step, with the step's length in seconds and the game time.")
            .event()
            .output("dt", "Step seconds", Number)
            .output("time", "Game time", Number)
            .done(),
        node(OnActionPressed, "event.action_pressed", C::Events, "When an action is pressed", "Runs in the step an input action (named in the game's input map) goes down.")
            .event()
            .input("action", "Action", Text)
            .constant()
            .required()
            .done(),
        node(OnKeyPressed, "event.key_pressed", C::Events, "When a key is pressed", "Runs in the step a physical input goes down, named like key:Space or mouse:left. Prefer actions, which players can rebind.")
            .event()
            .input("key", "Input", Text)
            .constant()
            .required()
            .done(),
        node(OnCollision, "event.collision", C::Events, "When this touches something", "Runs when this object's collider starts touching another, with the other object and the contact impulse.")
            .event()
            .output("other", "Other", Object)
            .output("impulse", "Impulse", Number)
            .done(),
        node(OnTrigger, "event.trigger", C::Events, "When something enters a trigger", "Runs when a collider enters this object's trigger volume, or this object enters another's.")
            .event()
            .output("other", "Other", Object)
            .done(),
        node(OnMessage, "event.message", C::Events, "When a message arrives", "Runs when any behaviour sends a message with this name, with the sender and the message's data.")
            .event()
            .input("name", "Message", Text)
            .constant()
            .required()
            .output("from", "From", Object)
            .output("data", "Data", Any)
            .done(),
        node(OnTimer, "event.timer", C::Events, "On a timer", "Runs after the given number of seconds of game time, once or again and again.")
            .event()
            .input("seconds", "Seconds", Number)
            .constant()
            .default(num(1.0))
            .input("repeat", "Repeat", Bool)
            .constant()
            .default(Value::Bool(true))
            .output("count", "Times run", Number)
            .done(),
        // flow
        node(Branch, "flow.branch", C::Flow, "If", "Carries on along Yes when the condition holds, otherwise along No.")
            .flow_in("in", "")
            .input("condition", "Condition", Bool)
            .required()
            .flow_out("yes", "Yes")
            .flow_out("no", "No")
            .done(),
        node(Sequence, "flow.sequence", C::Flow, "In order", "Runs each output in turn: the first to its end, then the second, and so on.")
            .flow_in("in", "")
            .flow_out("first", "First")
            .flow_out("second", "Second")
            .flow_out("third", "Third")
            .flow_out("fourth", "Fourth")
            .done(),
        node(ForEachTagged, "flow.for_each", C::Flow, "For each tagged object", "Runs Each once for every object carrying the tag, then Done.")
            .flow_in("in", "")
            .input("tag", "Tag", Text)
            .required()
            .flow_out("each", "Each")
            .output("item", "Object", Object)
            .output("index", "Index", Number)
            .flow_out("done", "Done")
            .done(),
        node(Repeat, "flow.repeat", C::Flow, "Repeat", "Runs Each the given number of times, counting from 0, then Done.")
            .flow_in("in", "")
            .input("count", "Times", Number)
            .default(num(1.0))
            .flow_out("each", "Each")
            .output("index", "Index", Number)
            .flow_out("done", "Done")
            .done(),
        node(Gate, "flow.gate", C::Flow, "Gate", "Lets flow from Enter through only while the gate is open. Open, Close and Toggle change it.")
            .flow_in("enter", "Enter")
            .flow_in("open", "Open")
            .flow_in("close", "Close")
            .flow_in("toggle", "Toggle")
            .input("start_open", "Starts open", Bool)
            .constant()
            .default(Value::Bool(true))
            .flow_out("exit", "")
            .done(),
        node(Delay, "flow.delay", C::Flow, "Wait", "Carries on after the given seconds of game time. Flow before the wait goes on straight away.")
            .flow_in("in", "")
            .input("seconds", "Seconds", Number)
            .default(num(1.0))
            .flow_out("then", "")
            .done(),
        node(DoOnce, "flow.do_once", C::Flow, "Only once", "Lets flow through the first time only, until Reset.")
            .flow_in("in", "")
            .flow_in("reset", "Reset")
            .flow_out("then", "")
            .done(),
        // maths
        binary(Add, "maths.add", "Add", "A plus B."),
        binary(Subtract, "maths.subtract", "Subtract", "A minus B."),
        binary(Multiply, "maths.multiply", "Multiply", "A times B."),
        binary(Divide, "maths.divide", "Divide", "A divided by B; 0 when B is 0."),
        node(Compare, "maths.compare", C::Maths, "Compare", "Whether A and B pass the test.")
            .input("a", "A", Number)
            .input("b", "B", Number)
            .input("test", "Test", Text)
            .constant()
            .choices(&COMPARE_TESTS)
            .output("result", "", Bool)
            .done(),
        node(Clamp, "maths.clamp", C::Maths, "Keep between", "The value, raised to the minimum or lowered to the maximum.")
            .input("value", "Value", Number)
            .input("min", "Minimum", Number)
            .input("max", "Maximum", Number)
            .default(num(1.0))
            .output("result", "", Number)
            .done(),
        node(Lerp, "maths.lerp", C::Maths, "Blend", "The number a fraction T of the way from A to B.")
            .input("a", "A", Number)
            .input("b", "B", Number)
            .default(num(1.0))
            .input("t", "T", Number)
            .default(num(0.5))
            .output("result", "", Number)
            .done(),
        node(Random, "maths.random", C::Maths, "Random number", "A number from the game's seeded random sequence, at least the minimum and below the maximum.")
            .input("min", "Minimum", Number)
            .input("max", "Maximum", Number)
            .default(num(1.0))
            .output("result", "", Number)
            .done(),
        node(And, "maths.and", C::Maths, "Both", "Whether A and B both hold.").input("a", "A", Bool).input("b", "B", Bool).output("result", "", Bool).done(),
        node(Or, "maths.or", C::Maths, "Either", "Whether A or B (or both) holds.").input("a", "A", Bool).input("b", "B", Bool).output("result", "", Bool).done(),
        node(Not, "maths.not", C::Maths, "Not", "True when the input is false.").input("value", "Value", Bool).output("result", "", Bool).done(),
        node(Sine, "maths.sin", C::Maths, "Sine", "The sine of an angle in radians.").input("angle", "Angle", Number).output("result", "", Number).done(),
        node(Cosine, "maths.cos", C::Maths, "Cosine", "The cosine of an angle in radians.").input("angle", "Angle", Number).output("result", "", Number).done(),
        node(Abs, "maths.abs", C::Maths, "Size", "The number without its sign.").input("value", "Value", Number).output("result", "", Number).done(),
        // vectors
        node(MakeVector, "vector.make", C::Vectors, "Make vector", "A vector from its X, Y and Z.")
            .input("x", "X", Number)
            .input("y", "Y", Number)
            .input("z", "Z", Number)
            .output("vector", "", Vector)
            .done(),
        node(SplitVector, "vector.split", C::Vectors, "Split vector", "A vector's X, Y and Z.")
            .input("vector", "", Vector)
            .output("x", "X", Number)
            .output("y", "Y", Number)
            .output("z", "Z", Number)
            .done(),
        vec2(VecAdd, "vector.add", "Add vectors", "A plus B, component by component."),
        vec2(VecSubtract, "vector.subtract", "Subtract vectors", "A minus B, component by component."),
        node(VecScale, "vector.scale", C::Vectors, "Scale vector", "The vector times a number.")
            .input("vector", "Vector", Vector)
            .input("factor", "By", Number)
            .default(num(1.0))
            .output("result", "", Vector)
            .done(),
        node(VecDot, "vector.dot", C::Vectors, "Dot product", "The sum of the products of A's and B's components.")
            .input("a", "A", Vector)
            .input("b", "B", Vector)
            .output("result", "", Number)
            .done(),
        vec2(VecCross, "vector.cross", "Cross product", "The vector square to both A and B, by the right-hand rule."),
        node(VecLength, "vector.length", C::Vectors, "Length", "How long the vector is.").input("vector", "", Vector).output("result", "", Number).done(),
        node(VecNormalize, "vector.normalize", C::Vectors, "Direction", "The vector scaled to length 1 (zero stays zero).")
            .input("vector", "", Vector)
            .output("result", "", Vector)
            .done(),
        node(VecDistance, "vector.distance", C::Vectors, "Distance", "How far apart two points are.")
            .input("a", "A", Vector)
            .input("b", "B", Vector)
            .output("result", "", Number)
            .done(),
        // objects
        node(SelfObject, "object.self", C::Objects, "This object", "The object this graph is running on.").output("object", "", Object).done(),
        node(FindByName, "object.find_by_name", C::Objects, "Find by name", "The first object in the scene with this name.")
            .input("name", "Name", Text)
            .output("object", "", Object)
            .output("found", "Found", Bool)
            .done(),
        node(FindByTag, "object.find_by_tag", C::Objects, "Find by tag", "The first object in the scene carrying this tag.")
            .input("tag", "Tag", Text)
            .output("object", "", Object)
            .output("found", "Found", Bool)
            .done(),
        node(IsValid, "object.is_valid", C::Objects, "Still here", "Whether the object is in the scene (not removed).")
            .input("object", "Object", Object)
            .output("result", "", Bool)
            .done(),
        node(GetTransform, "object.get_transform", C::Objects, "Placement", "Where the object is relative to its parent, its turn as angles in radians about X, Y and Z, its scale, its place in the scene and the way it faces.")
            .target()
            .output("position", "Position", Vector)
            .output("rotation", "Rotation", Vector)
            .output("scale", "Scale", Vector)
            .output("world_position", "Scene position", Vector)
            .output("forward", "Facing", Vector)
            .done(),
        node(SetTransform, "object.set_transform", C::Objects, "Place", "Sets the object's position, rotation (angles in radians) and scale relative to its parent. Inputs left unset keep their current value.")
            .flow_in("in", "")
            .target()
            .input("position", "Position", Vector)
            .default(Value::None)
            .input("rotation", "Rotation", Vector)
            .default(Value::None)
            .input("scale", "Scale", Vector)
            .default(Value::None)
            .flow_out("then", "")
            .done(),
        node(Move, "object.move", C::Objects, "Move", "Moves the object by an offset, along its parent's axes or its own.")
            .flow_in("in", "")
            .target()
            .input("offset", "Offset", Vector)
            .input("space", "Along", Text)
            .constant()
            .choices(&SPACES)
            .flow_out("then", "")
            .done(),
        node(Rotate, "object.rotate", C::Objects, "Turn", "Turns the object by an angle in radians about an axis, of its parent or its own.")
            .flow_in("in", "")
            .target()
            .input("axis", "Axis", Vector)
            .default(Value::Vector([0.0, 0.0, 1.0]))
            .input("angle", "Angle", Number)
            .input("space", "About", Text)
            .constant()
            .choices(&SPACES)
            .flow_out("then", "")
            .done(),
        node(LookAt, "object.look_at", C::Objects, "Face towards", "Turns the object so its front (its own +Y) points at a position in its parent's space, keeping +Z up.")
            .flow_in("in", "")
            .target()
            .input("target", "Position", Vector)
            .flow_out("then", "")
            .done(),
        node(Spawn, "object.spawn", C::Objects, "Create from prefab", "Places a new copy of a prefab, optionally under a parent object.")
            .flow_in("in", "")
            .input("prefab", "Prefab", Text)
            .required()
            .input("position", "Position", Vector)
            .input("rotation", "Rotation", Vector)
            .input("parent", "Parent", Object)
            .flow_out("then", "")
            .output("spawned", "New object", Object)
            .done(),
        node(Despawn, "object.despawn", C::Objects, "Remove", "Removes the object and everything under it at the end of the step.")
            .flow_in("in", "")
            .target()
            .flow_out("then", "")
            .done(),
        node(GetProperty, "object.get_property", C::Objects, "Behaviour property", "A property of the object's behaviours, as set in the inspector.")
            .target()
            .input("name", "Property", Text)
            .required()
            .output("value", "", Any)
            .done(),
        node(SetProperty, "object.set_property", C::Objects, "Set behaviour property", "Changes a property of the object's behaviours.")
            .flow_in("in", "")
            .target()
            .input("name", "Property", Text)
            .required()
            .input("value", "Value", Any)
            .flow_out("then", "")
            .done(),
        // input
        node(ActionValue, "input.action", C::Input, "Action value", "How far an input action is pushed this step, from -1 to 1, and whether it is held.")
            .input("action", "Action", Text)
            .required()
            .output("value", "Value", Number)
            .output("held", "Held", Bool)
            .done(),
        // messages
        node(SendMessage, "message.send", C::Messages, "Send message", "Sends a named message, with data, to every behaviour listening for it.")
            .flow_in("in", "")
            .input("name", "Message", Text)
            .required()
            .input("data", "Data", Any)
            .flow_out("then", "")
            .done(),
        // physics
        node(ApplyImpulse, "physics.impulse", C::Physics, "Push", "Asks physics to push the object with an impulse in newton-seconds, in scene axes.")
            .flow_in("in", "")
            .target()
            .input("impulse", "Impulse", Vector)
            .flow_out("then", "")
            .done(),
        node(SetVelocity, "physics.set_velocity", C::Physics, "Set speed", "Asks physics to set the object's velocity in metres per second, in scene axes.")
            .flow_in("in", "")
            .target()
            .input("velocity", "Velocity", Vector)
            .flow_out("then", "")
            .done(),
        node(DriveJoint, "physics.joint", C::Physics, "Drive joint", "Asks physics to run one of the joints the object's design kept (turret, wheel, slider) at a rate in rad/s or m/s; 0 holds it still.")
            .flow_in("in", "")
            .target()
            .input("joint", "Joint", Text)
            .required()
            .input("rate", "Rate", Number)
            .flow_out("then", "")
            .done(),
        node(DriveVehicle, "physics.vehicle", C::Physics, "Drive vehicle", "Asks physics to drive the object's vehicle: drive and steer from -1 to 1; steer 1 turns right.")
            .flow_in("in", "")
            .target()
            .input("drive", "Drive", Number)
            .input("steer", "Steer", Number)
            .flow_out("then", "")
            .done(),
        // variables
        node(GetVariable, "variable.get", C::Variables, "Graph variable", "The value of one of this graph's variables (each object running the graph has its own).")
            .input("name", "Variable", Text)
            .constant()
            .required()
            .output("value", "", Any)
            .done(),
        node(SetVariable, "variable.set", C::Variables, "Set graph variable", "Changes one of this graph's variables.")
            .flow_in("in", "")
            .input("name", "Variable", Text)
            .constant()
            .required()
            .input("value", "Value", Any)
            .flow_out("then", "")
            .output("value", "", Any)
            .done(),
        node(GetObjectVariable, "variable.get_object", C::Variables, "Object variable", "A variable kept on an object, shared by every graph and script on it.")
            .target()
            .input("name", "Variable", Text)
            .required()
            .output("value", "", Any)
            .done(),
        node(SetObjectVariable, "variable.set_object", C::Variables, "Set object variable", "Changes a variable kept on an object; it is saved with the object.")
            .flow_in("in", "")
            .target()
            .input("name", "Variable", Text)
            .required()
            .input("value", "Value", Any)
            .flow_out("then", "")
            .done(),
        // debug
        node(Print, "debug.print", C::Debug, "Show in log", "Writes the value to the Game View's log.").flow_in("in", "").input("value", "Value", Any).flow_out("then", "").done(),
        // joints and animation
        node(JointGet, "joint.get", C::Animation, "Joint", "Where one of the object's joints is (radians or metres), where a drive is taking it, how fast it moved and its limits (both 0 when it has none).")
            .target()
            .input("joint", "Joint", Text)
            .required()
            .output("value", "Value", Number)
            .output("target", "Target", Number)
            .output("velocity", "Speed", Number)
            .output("min", "Lower limit", Number)
            .output("max", "Upper limit", Number)
            .output("found", "Found", Bool)
            .done(),
        node(JointSet, "joint.set", C::Animation, "Set joint", "Places one of the object's joints now, within its limits, and ends any drive.")
            .flow_in("in", "")
            .target()
            .input("joint", "Joint", Text)
            .required()
            .input("value", "Value", Number)
            .flow_out("then", "")
            .done(),
        node(JointDrive, "joint.drive", C::Animation, "Drive joint", "Moves one of the object's joints toward a target at a speed per second (0: in one step), within its limits.")
            .flow_in("in", "")
            .target()
            .input("joint", "Joint", Text)
            .required()
            .input("target", "Target", Number)
            .input("speed", "Speed", Number)
            .default(Value::Number(1.0))
            .flow_out("then", "")
            .done(),
        node(JointBaked, "joint.baked", C::Animation, "Kept joint", "A joint as the build kept it from the design's assembly: its kind, the parts it joins, where it sits and its axis (in the parent part's frame).")
            .target()
            .input("joint", "Joint", Text)
            .required()
            .output("kind", "Kind", Text)
            .output("parent", "Parent part", Text)
            .output("child", "Child part", Text)
            .output("position", "Position", Vector)
            .output("axis", "Axis", Vector)
            .output("found", "Found", Bool)
            .done(),
        node(ClipPlay, "animation.play", C::Animation, "Play clip", "Starts one of the object's animation clips, cross-fading from the clip playing over the given seconds.")
            .flow_in("in", "")
            .target()
            .input("clip", "Clip", Text)
            .required()
            .input("fade", "Fade seconds", Number)
            .input("speed", "Speed", Number)
            .default(Value::Number(1.0))
            .flow_out("then", "")
            .done(),
        node(ClipStop, "animation.stop", C::Animation, "Stop clip", "Stops the object's animation where it is.").flow_in("in", "").target().flow_out("then", "").done(),
        node(ClipSeek, "animation.seek", C::Animation, "Seek clip", "Puts the object's clip at a time in seconds and shows that pose now; events in between do not fire.")
            .flow_in("in", "")
            .target()
            .input("time", "Time", Number)
            .flow_out("then", "")
            .done(),
        node(ClipState, "animation.state", C::Animation, "Clip state", "The clip the object plays, its time and length in seconds, and whether it is moving.")
            .target()
            .output("clip", "Clip", Text)
            .output("time", "Time", Number)
            .output("length", "Length", Number)
            .output("playing", "Playing", Bool)
            .done(),
    ]
}

struct Library {
    nodes: Vec<NodeDescriptor>,
    by_kind: BTreeMap<&'static str, usize>,
}

fn library() -> &'static Library {
    static LIB: OnceLock<Library> = OnceLock::new();
    LIB.get_or_init(|| {
        let nodes = build();
        let by_kind = nodes.iter().enumerate().map(|(i, d)| (d.kind, i)).collect();
        Library { nodes, by_kind }
    })
}

/// Every node kind, in palette order.
pub fn descriptors() -> &'static [NodeDescriptor] {
    &library().nodes
}

/// The descriptor of a node kind, if the library has it.
pub fn descriptor(kind: &str) -> Option<&'static NodeDescriptor> {
    let lib = library();
    lib.by_kind.get(kind).and_then(|i| lib.nodes.get(*i))
}

/// Everything the editor canvas needs to draw and check graphs, as JSON: the format tag, the
/// pin types, the implicit conversions and every node descriptor.
pub fn library_json() -> serde_json::Value {
    serde_json::json!({
        "format": crate::LIBRARY_FORMAT,
        "pin_types": PinType::ALL,
        "conversions": crate::conversions(),
        "nodes": descriptors(),
    })
}
