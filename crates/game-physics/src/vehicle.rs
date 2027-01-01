//! A simple vehicle: drive and steer inputs turned into joint motors (wheels, sprockets, steering
//! knuckles) or, for a vehicle whose running gear is rigid, into a push and a turn on its body.
use serde::{Deserialize, Serialize};
use solidcraft_game_core::{Component, GameObject, Vec3};

/// The kind of the [`Component::Custom`] that makes an object a vehicle.
pub const VEHICLE_KIND: &str = "vehicle";

/// How the inputs reach the ground.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum VehicleKind {
    /// Skid steering: the left side runs at `drive + steer`, the right at `drive - steer`.
    #[default]
    Tracked,
    /// Every drive joint runs at `drive`; steering joints turn to `steer × max_steer`.
    Wheeled,
}

/// A vehicle's set-up: the data of a `{"type": "custom", "kind": "vehicle"}` component on an
/// object whose design kept its joints. Joint names are the design's. Every field is optional.
///
/// `steer` +1 turns toward the vehicle's right (clockwise seen from above).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Vehicle {
    pub kind: VehicleKind,
    /// Joints on the left side (sprockets, left wheels), driven at `drive + steer` when tracked.
    pub left: Vec<String>,
    /// Joints on the right side, driven at `drive - steer` when tracked.
    pub right: Vec<String>,
    /// Joints driven at `drive` on either kind (a wheeled car's driven axle).
    pub drive: Vec<String>,
    /// Steering joints, held at `steer × max_steer` (wheeled).
    pub steer: Vec<String>,
    /// Joint rate at full input, rad/s (or m/s for a sliding joint).
    pub max_rate: f64,
    /// Steering angle at full input, rad.
    pub max_steer: f64,
    /// Most torque (N·m) or force (N) each driven joint's motor gives; 0: no limit.
    pub max_force: f64,
    /// For rigid running gear: the push at full drive, N, along `forward` (the body's own axes).
    pub force: f64,
    /// For rigid running gear: the turn at full steer, N·m, about `up` (the body's own axes).
    pub torque: f64,
    pub forward: Vec3,
    pub up: Vec3,
    /// With rigid running gear: when above 0, `drive` asks for a speed (drive × `max_speed`
    /// forward, drive × `reverse_speed` back, m/s) and the push (at most `force`) holds it, the
    /// way a tracked vehicle's transmission does; 0: `drive` is a share of `force`.
    pub max_speed: f64,
    /// Top speed in reverse, m/s, when `max_speed` is set (0: as `max_speed`).
    pub reverse_speed: f64,
    /// With rigid running gear: when above 0, `steer` asks for a turn rate (rad/s, at most
    /// `torque`), as `max_speed` does for speed.
    pub max_turn_rate: f64,
    /// Tracks or tyres that do not slide sideways: up to this share (0..1) of `force` pushes
    /// against the body's sideways speed.
    pub grip: f64,
    /// Input actions read every step when no `physics.vehicle` request has come.
    pub drive_action: Option<String>,
    pub steer_action: Option<String>,
}

impl Default for Vehicle {
    fn default() -> Self {
        Vehicle {
            kind: VehicleKind::Tracked,
            left: Vec::new(),
            right: Vec::new(),
            drive: Vec::new(),
            steer: Vec::new(),
            max_rate: 10.0,
            max_steer: 0.5,
            max_force: 0.0,
            force: 0.0,
            torque: 0.0,
            forward: [1.0, 0.0, 0.0],
            up: [0.0, 0.0, 1.0],
            max_speed: 0.0,
            reverse_speed: 0.0,
            max_turn_rate: 0.0,
            grip: 0.0,
            drive_action: None,
            steer_action: None,
        }
    }
}

/// The most joints one vehicle lists.
const MAX_VEHICLE_JOINTS: usize = 256;

impl Vehicle {
    /// The object's vehicle component, if it has a readable one.
    pub fn of(object: &GameObject) -> Option<Result<Vehicle, String>> {
        let data = object.components.iter().find_map(|c| match c {
            Component::Custom { kind, data } if kind == VEHICLE_KIND => Some(data),
            _ => None,
        })?;
        Some(serde_json::from_value::<Vehicle>(data.clone()).map_err(|e| format!("vehicle: {e}")).and_then(Vehicle::checked))
    }

    fn checked(self) -> Result<Vehicle, String> {
        let numbers = [
            self.max_rate,
            self.max_steer,
            self.max_force,
            self.force,
            self.torque,
            self.max_speed,
            self.reverse_speed,
            self.max_turn_rate,
            self.grip,
        ];
        if !numbers.iter().chain(self.forward.iter()).chain(self.up.iter()).all(|v| v.is_finite() && v.abs() <= crate::convert::MAX_MAGNITUDE) {
            return Err("vehicle: every number must be finite".into());
        }
        if [self.max_speed, self.reverse_speed, self.max_turn_rate, self.grip].iter().any(|v| *v < 0.0) {
            return Err("vehicle: speeds, turn rate and grip must not be negative".into());
        }
        if self.left.len() + self.right.len() + self.drive.len() + self.steer.len() > MAX_VEHICLE_JOINTS {
            return Err(format!("vehicle: more than {MAX_VEHICLE_JOINTS} joints"));
        }
        Ok(self)
    }

    /// The joint rates and steering angles for these inputs: `(joint, Rate(r) | Angle(a))`.
    pub(crate) fn motors(&self, drive: f64, steer: f64) -> Vec<(&str, Motor)> {
        let (drive, steer) = (drive.clamp(-1.0, 1.0), steer.clamp(-1.0, 1.0));
        let (left, right) = match self.kind {
            VehicleKind::Tracked => ((drive + steer).clamp(-1.0, 1.0), (drive - steer).clamp(-1.0, 1.0)),
            VehicleKind::Wheeled => (drive, drive),
        };
        let mut out = Vec::new();
        out.extend(self.left.iter().map(|j| (j.as_str(), Motor::Rate(left * self.max_rate))));
        out.extend(self.right.iter().map(|j| (j.as_str(), Motor::Rate(right * self.max_rate))));
        out.extend(self.drive.iter().map(|j| (j.as_str(), Motor::Rate(drive * self.max_rate))));
        out.extend(self.steer.iter().map(|j| (j.as_str(), Motor::Angle(-steer * self.max_steer))));
        out
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum Motor {
    Rate(f64),
    Angle(f64),
}
