//! TypeScript behaviours on craft-script's runtime (QuickJS-NG, types stripped by oxc).
//!
//! craft-script gives every run a fresh, sandboxed QuickJS runtime. One step of one behaviour
//! module is one run: the game prelude (the API in game.d.ts), then the module, then a call to the
//! driver, which runs the module's hooks for every object that carries it and hands back each
//! object's `state` and error. The world is lent to the run's host functions for its length, so
//! `world.find`, `obj.transform = ...` and `world.spawn` act on it directly; data crosses as JSON.
use std::sync::{Arc, Mutex, MutexGuard};

use craft_script::ts::{TsLimits, TsProfile, TsRuntime};
use craft_script::{HostError, Maths, ProfileError, Run, ScriptError};
use serde_json::{Value as Json, json};
use solidcraft_game_core::animation::PlayOptions;
use solidcraft_game_core::{Game, GameError, ObjectId, Scene, Transform, World};

use crate::api::{BehaviourCtx, Shared};
use crate::module::BehaviourModule;

/// The API a behaviour module sees, as a TypeScript declaration file: give it to an editor (or
/// `tsc`) next to the game's scripts to type-check them.
pub const GAME_D_TS: &str = include_str!("game.d.ts");
/// The prelude that implements it on the host's functions.
pub const PRELUDE: &str = include_str!("prelude.ts");
const PRELUDE_FILE: &str = "game.ts";

/// The limits of one behaviour module's step. The operation budget is what stops a runaway loop
/// the same way on every machine; the wall time is a backstop where the host gives a clock.
pub fn step_limits() -> TsLimits {
    TsLimits {
        operations: 20_000_000,
        memory_bytes: 32 << 20,
        stack_bytes: 512 << 10,
        source_bytes: 256 << 10,
        output_bytes: 64 << 10,
        host_calls: 100_000,
        wall_ms: 250,
    }
}

/// The deterministic maths `Math.sin` and the rest use (solidcore's, as the CAD scripts do).
pub fn maths() -> Maths {
    use cad_geom::det;
    Maths {
        sin: det::sin,
        cos: det::cos,
        tan: det::tan,
        asin: det::asin,
        acos: det::acos,
        atan: det::atan,
        atan2: det::atan2,
        sinh: det::sinh,
        cosh: det::cosh,
        tanh: det::tanh,
        asinh: det::asinh,
        acosh: det::acosh,
        atanh: det::atanh,
        exp: det::exp,
        ln: det::ln,
        log10: det::log10,
        log: det::log,
        powf: det::powf,
        powi: det::powi,
        cbrt: det::cbrt,
        hypot: det::hypot,
    }
}

/// What the host functions reach during a run.
pub(crate) struct HostState {
    /// The world, lent for the run.
    pub(crate) world: Option<World>,
    pub(crate) shared: Shared,
    /// The step's data for the driver: time and every object's instance.
    pub(crate) frame: Json,
    /// The object whose hook is running, as the prelude last said (`None`: the module's top level).
    pub(crate) current: Option<ObjectId>,
}

pub(crate) fn lock(m: &Mutex<HostState>) -> MutexGuard<'_, HostState> {
    m.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// One object's outcome of a module's step.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct InstanceResult {
    pub id: ObjectId,
    pub index: usize,
    /// The object's new `state`, if it was JSON.
    pub state: Option<Json>,
    /// `(hook, message, line, column)` of the hook that failed.
    pub error: Option<(String, String, Option<usize>, Option<usize>)>,
}

/// The TypeScript side of the script system.
pub(crate) struct TsBehaviours {
    runtime: TsRuntime,
    pub(crate) host: Arc<Mutex<HostState>>,
    /// A world to leave in the caller's place while the real one is lent to a run.
    spare: Option<World>,
}

fn failed(e: impl std::fmt::Display) -> HostError {
    HostError::failed(e.to_string())
}

fn id_arg(args: &[Json], i: usize, what: &str) -> Result<ObjectId, HostError> {
    match args.get(i).and_then(Json::as_f64) {
        Some(v) if v >= 0.0 && v.fract() == 0.0 && v <= 9_007_199_254_740_991.0 => Ok(ObjectId(v as u64)),
        _ => Err(HostError::failed(format!("{what}: expected an object or its id"))),
    }
}

fn opt_id_arg(args: &[Json], i: usize, what: &str) -> Result<Option<ObjectId>, HostError> {
    match args.get(i) {
        None | Some(Json::Null) => Ok(None),
        Some(_) => id_arg(args, i, what).map(Some),
    }
}

fn str_arg<'a>(args: &'a [Json], i: usize, what: &str) -> Result<&'a str, HostError> {
    args.get(i).and_then(Json::as_str).ok_or_else(|| HostError::failed(format!("{what}: expected a string")))
}

fn num_arg(args: &[Json], i: usize, what: &str) -> Result<f64, HostError> {
    args.get(i).and_then(Json::as_f64).filter(|v| v.is_finite()).ok_or_else(|| HostError::failed(format!("{what}: expected a finite number")))
}

fn vec3_arg(v: Option<&Json>, what: &str) -> Result<[f64; 3], HostError> {
    let bad = || HostError::failed(format!("{what}: expected [x, y, z] of numbers"));
    let a = v.and_then(Json::as_array).ok_or_else(bad)?;
    match a.as_slice() {
        [x, y, z] => Ok([x.as_f64().ok_or_else(bad)?, y.as_f64().ok_or_else(bad)?, z.as_f64().ok_or_else(bad)?]),
        _ => Err(bad()),
    }
}

/// A transform from JSON: any of its fields may be left out (identity's value).
fn transform_arg(v: Option<&Json>, what: &str) -> Result<Transform, HostError> {
    match v {
        None | Some(Json::Null) => Ok(Transform::IDENTITY),
        Some(v) => serde_json::from_value(v.clone()).map_err(|e| HostError::failed(format!("{what}: not a transform: {e}"))),
    }
}

fn to_json<T: serde::Serialize>(v: &T) -> Result<Json, HostError> {
    serde_json::to_value(v).map_err(failed)
}

/// Runs `f` with the lent world as the object the current hook runs for.
fn with_ctx<T>(host: &Mutex<HostState>, f: impl FnOnce(&mut BehaviourCtx<'_>) -> Result<T, HostError>) -> Result<T, HostError> {
    let mut guard = lock(host);
    let st = &mut *guard;
    let me = st.current.unwrap_or(ObjectId(0));
    let dt = st.frame.get("dt").and_then(Json::as_f64).unwrap_or(0.0);
    let Some(world) = st.world.as_mut() else { return Err(HostError::failed("the game world is not running")) };
    let mut ctx = BehaviourCtx::new(world, &mut st.shared, me, 0, dt);
    f(&mut ctx)
}

/// The sender for a call that acts as the current object (messages, impulses): only inside a hook.
fn sender(host: &Mutex<HostState>, args: &[Json], what: &str) -> Result<ObjectId, HostError> {
    let from =
        opt_id_arg(args, 0, what)?.ok_or_else(|| HostError::failed(format!("{what} can only be called inside a hook (onStart, onStep, ...)")))?;
    lock(host).current = Some(from);
    Ok(from)
}

/// A host function: the shared state and the script's arguments.
type Native = fn(&Mutex<HostState>, &[Json]) -> Result<Json, HostError>;

fn profile(host: &Arc<Mutex<HostState>>, limits: TsLimits) -> TsProfile {
    let natives: Vec<(&str, Native)> = vec![
        ("__game.frame", |h, _| {
            let mut g = lock(h);
            g.current = None;
            Ok(g.frame.clone())
        }),
        ("__game.info", |h, a| {
            let id = id_arg(a, 0, "world.get")?;
            with_ctx(h, |c| Ok(c.world.scene.get(id).map_or(Json::Null, |o| json!({"name": o.name, "tags": o.tags}))))
        }),
        ("__game.find", |h, a| {
            let name = str_arg(a, 0, "world.find")?;
            with_ctx(h, |c| Ok(c.find(name).map_or(Json::Null, |id| json!(id.0))))
        }),
        ("__game.findAll", |h, a| {
            let tag = str_arg(a, 0, "world.findAll")?;
            with_ctx(h, |c| Ok(json!(c.find_all(tag).iter().map(|i| i.0).collect::<Vec<_>>())))
        }),
        ("__game.getTransform", |h, a| {
            let id = id_arg(a, 0, "transform")?;
            with_ctx(h, |c| to_json(&c.transform(id).map_err(failed)?))
        }),
        ("__game.setTransform", |h, a| {
            let id = id_arg(a, 0, "transform")?;
            let t = transform_arg(a.get(1), "transform")?;
            with_ctx(h, |c| c.set_transform(id, t).map(|()| Json::Null).map_err(failed))
        }),
        ("__game.setTransformPart", |h, a| {
            let id = id_arg(a, 0, "transform")?;
            let part = str_arg(a, 1, "transform")?;
            let bad = || HostError::failed(format!("transform.{part}: expected an array of finite numbers"));
            let numbers: Vec<f64> =
                a.get(2).and_then(Json::as_array).ok_or_else(bad)?.iter().map(Json::as_f64).collect::<Option<_>>().ok_or_else(bad)?;
            with_ctx(h, |c| {
                let mut t = c.transform(id).map_err(failed)?;
                match (part, numbers.as_slice()) {
                    ("translation", &[x, y, z]) => t.translation = [x, y, z],
                    ("scale", &[x, y, z]) => t.scale = [x, y, z],
                    ("rotation", &[x, y, z, w]) => t.rotation = [x, y, z, w],
                    _ => return Err(bad()),
                }
                c.set_transform(id, t).map(|()| Json::Null).map_err(failed)
            })
        }),
        ("__game.worldTransform", |h, a| {
            let id = id_arg(a, 0, "worldTransform")?;
            with_ctx(h, |c| to_json(&c.world_transform(id).map_err(failed)?))
        }),
        ("__game.getComponent", |h, a| {
            let id = id_arg(a, 0, "getComponent")?;
            let kind = str_arg(a, 1, "getComponent")?;
            with_ctx(h, |c| Ok(c.component(id, kind).map_err(failed)?.unwrap_or(Json::Null)))
        }),
        ("__game.setComponent", |h, a| {
            let id = id_arg(a, 0, "setComponent")?;
            let v = a.get(1).cloned().unwrap_or(Json::Null);
            with_ctx(h, |c| c.set_component(id, v).map(|()| Json::Null).map_err(failed))
        }),
        ("__game.getProperty", |h, a| {
            let id = id_arg(a, 0, "getProperty")?;
            let index = a.get(1).and_then(Json::as_u64).map(|i| i as usize);
            let name = str_arg(a, 2, "getProperty")?;
            with_ctx(h, |c| Ok(c.property_of(id, index, name).unwrap_or(Json::Null)))
        }),
        ("__game.setProperty", |h, a| {
            let id = id_arg(a, 0, "setProperty")?;
            let index = a.get(1).and_then(Json::as_u64).map(|i| i as usize);
            let name = str_arg(a, 2, "setProperty")?;
            let v = a.get(3).cloned().unwrap_or(Json::Null);
            with_ctx(h, |c| c.set_property_of(id, index, name, v).map(|()| Json::Null).map_err(failed))
        }),
        ("__game.spawn", |h, a| {
            let prefab = str_arg(a, 0, "world.spawn")?;
            let at = transform_arg(a.get(1), "world.spawn")?;
            let parent = opt_id_arg(a, 2, "world.spawn")?;
            with_ctx(h, |c| c.spawn(prefab, at, parent).map(|id| json!(id.0)).map_err(failed))
        }),
        ("__game.despawn", |h, a| {
            let id = id_arg(a, 0, "world.despawn")?;
            with_ctx(h, |c| {
                c.despawn(id);
                Ok(Json::Null)
            })
        }),
        ("__game.send", |h, a| {
            sender(h, a, "world.send")?;
            let name = str_arg(a, 1, "world.send")?;
            let data = a.get(2).cloned().unwrap_or(Json::Null);
            let to = opt_id_arg(a, 3, "world.send")?;
            with_ctx(h, |c| c.send(name, data, to).map(|()| Json::Null).map_err(failed))
        }),
        ("__game.impulse", |h, a| {
            sender(h, a, "physics.applyImpulse")?;
            let target = id_arg(a, 1, "physics.applyImpulse")?;
            let impulse = vec3_arg(a.get(2), "physics.applyImpulse")?;
            let point = match a.get(3) {
                None | Some(Json::Null) => None,
                v => Some(vec3_arg(v, "physics.applyImpulse")?),
            };
            with_ctx(h, |c| c.apply_impulse(target, impulse, point).map(|()| Json::Null).map_err(failed))
        }),
        ("__game.physics", |h, a| {
            sender(h, a, "physics")?;
            let name = str_arg(a, 1, "physics")?;
            let data = a.get(2).cloned().unwrap_or(Json::Null);
            with_ctx(h, |c| c.physics_request(name, data).map(|()| Json::Null).map_err(failed))
        }),
        ("__game.action", |h, a| {
            let name = str_arg(a, 0, "input.action")?;
            with_ctx(h, |c| Ok(json!(c.action(name))))
        }),
        ("__game.pressed", |h, a| {
            let name = str_arg(a, 0, "input.pressed")?;
            with_ctx(h, |c| Ok(json!(c.pressed(name))))
        }),
        ("__game.random", |h, _| with_ctx(h, |c| Ok(json!(c.random())))),
        ("__game.joint", |h, a| {
            let id = id_arg(a, 0, "joint")?;
            let name = str_arg(a, 1, "joint")?;
            with_ctx(h, |c| {
                if !c.exists(id) {
                    return Err(failed(GameError::NoObject(id)));
                }
                match c.joint(id, name) {
                    Ok(j) => to_json(&j),
                    Err(_) => Ok(Json::Null),
                }
            })
        }),
        ("__game.joints", |h, a| {
            let id = id_arg(a, 0, "joints")?;
            with_ctx(h, |c| to_json(&c.joint_names(id).map_err(failed)?))
        }),
        ("__game.jointSet", |h, a| {
            let id = id_arg(a, 0, "joint.value")?;
            let name = str_arg(a, 1, "joint.value")?;
            let v = num_arg(a, 2, "joint.value")?;
            with_ctx(h, |c| c.set_joint(id, name, v).map(|v| json!(v)).map_err(failed))
        }),
        ("__game.jointDrive", |h, a| {
            let id = id_arg(a, 0, "joint.driveTo")?;
            let name = str_arg(a, 1, "joint.driveTo")?;
            let target = num_arg(a, 2, "joint.driveTo")?;
            let speed = num_arg(a, 3, "joint.driveTo")?;
            with_ctx(h, |c| c.drive_joint(id, name, target, speed).map(|()| Json::Null).map_err(failed))
        }),
        ("__game.jointStop", |h, a| {
            let id = id_arg(a, 0, "joint.stop")?;
            let name = str_arg(a, 1, "joint.stop")?;
            with_ctx(h, |c| c.stop_joint(id, name).map(|()| Json::Null).map_err(failed))
        }),
        ("__game.anim", |h, a| {
            let id = id_arg(a, 0, "animation")?;
            let op = str_arg(a, 1, "animation")?;
            with_ctx(h, |c| match op {
                "play" => {
                    let clip = str_arg(a, 2, "animation.play")?;
                    let o = a.get(3);
                    let opt = |k: &str, d: f64| -> Result<f64, HostError> {
                        match o.and_then(|o| o.get(k)) {
                            None | Some(Json::Null) => Ok(d),
                            Some(v) => v.as_f64().ok_or_else(|| HostError::failed(format!("animation.play: {k} is not a number"))),
                        }
                    };
                    let options = PlayOptions { fade: opt("fade", 0.0)?, speed: opt("speed", 1.0)?, from: opt("from", 0.0)? };
                    c.play_clip(id, clip, options).map(|()| Json::Null).map_err(failed)
                }
                "stop" => c.stop_clip(id).map(|()| Json::Null).map_err(failed),
                "seek" => c.seek_clip(id, num_arg(a, 2, "animation.seek")?).map(|()| Json::Null).map_err(failed),
                "speed" => c.set_clip_speed(id, num_arg(a, 2, "animation.speed")?).map(|()| Json::Null).map_err(failed),
                "state" => to_json(&c.animation_state(id).map_err(failed)?),
                "clips" => to_json(&c.clip_names(id).map_err(failed)?),
                other => Err(HostError::failed(format!("animation: unknown operation {other:?}"))),
            })
        }),
    ];
    natives.into_iter().fold(TsProfile::new(limits).maths(maths()).prelude(PRELUDE_FILE, PRELUDE), |p, (name, f)| {
        let h = host.clone();
        p.function(name, move |_, args| f(&h, args))
    })
}

/// A world that stands in the caller's place while the real one is lent to a run.
fn placeholder() -> Result<World, GameError> {
    let game = Game { scenes: vec![Scene::new("")], ..Game::default() };
    World::new(game, Some(""))
}

impl TsBehaviours {
    pub(crate) fn new(limits: TsLimits, seed: u64) -> Result<TsBehaviours, ProfileError> {
        let host = Arc::new(Mutex::new(HostState { world: None, shared: Shared::new(seed), frame: Json::Null, current: None }));
        let runtime = TsRuntime::new(profile(&host, limits))?;
        Ok(TsBehaviours { runtime, host, spare: None })
    }

    /// One step of `module` for the objects in `frame`. `Err` means the whole run ended (a limit,
    /// Stop, a parse error); each object's own hook errors are in its result.
    pub(crate) fn run(&mut self, module: &BehaviourModule, world: &mut World, frame: Json, run: &Run) -> Result<Vec<InstanceResult>, ScriptError> {
        let internal = |m: String| ScriptError::Internal { message: m };
        let spare = match self.spare.take() {
            Some(w) => w,
            None => placeholder().map_err(|e| internal(e.to_string()))?,
        };
        let real = std::mem::replace(world, spare);
        {
            let mut g = lock(&self.host);
            g.world = Some(real);
            g.frame = frame;
            g.current = None;
        }
        let source = driven(module);
        let outcome = self.runtime.run(&source, run);
        let back = {
            let mut g = lock(&self.host);
            g.frame = Json::Null;
            g.current = None;
            g.world.take()
        };
        match back {
            Some(real) => self.spare = Some(std::mem::replace(world, real)),
            None => return Err(internal("the game world was not handed back by the script run".into())),
        }
        let outcome = outcome?;
        Ok(results(&outcome.value))
    }
}

/// The module's source with the driver call after it, on lines of its own.
fn driven(module: &BehaviourModule) -> String {
    let hooks: Vec<String> = crate::module::HOOKS
        .iter()
        .map(|h| match module.hook(h) {
            Some(local) => format!("{h}: (typeof {local} === 'function' ? {local} : undefined)"),
            None => format!("{h}: undefined"),
        })
        .collect();
    format!("{}\n;__game_drive({{ {} }});\n", module.source, hooks.join(", "))
}

fn results(value: &Json) -> Vec<InstanceResult> {
    let Some(list) = value.as_array() else { return Vec::new() };
    list.iter()
        .filter_map(|r| {
            let id = ObjectId(r.get("id")?.as_u64()?);
            let index = usize::try_from(r.get("index")?.as_u64()?).ok()?;
            let state = r.get("state").and_then(Json::as_str).and_then(|s| serde_json::from_str(s).ok());
            let error = r.get("error").filter(|e| !e.is_null()).map(|e| {
                let text = |k: &str| e.get(k).and_then(Json::as_str).unwrap_or_default().to_owned();
                let num = |k: &str| e.get(k).and_then(Json::as_u64).map(|n| n as usize);
                (text("hook"), text("message"), num("line"), num("column"))
            });
            Some(InstanceResult { id, index, state, error })
        })
        .collect()
}
