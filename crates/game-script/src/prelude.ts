// The game API behaviours call (game.d.ts declares it), written on the host's `__game.*`
// functions, and the driver that calls a module's hooks for each of its objects in one step.
// Runs before every behaviour module, in the same global scope.
(function () {
  const g: any = globalThis;
  const h: any = g.__game;
  delete g.__game;

  const idOf = (o: any): number | null => (o == null ? null : typeof o === "number" ? o : o.id);

  class GameObject {
    readonly id: number;
    constructor(id: number) {
      this.id = id;
    }
    get name(): string {
      const i = h.info(this.id);
      return i ? i.name : "";
    }
    get tags(): string[] {
      const i = h.info(this.id);
      return i ? i.tags : [];
    }
    get alive(): boolean {
      return h.info(this.id) != null;
    }
    get transform(): any {
      return h.getTransform(this.id);
    }
    set transform(t: any) {
      h.setTransform(this.id, t);
    }
    get position(): number[] {
      return h.getTransform(this.id).translation;
    }
    set position(p: number[]) {
      h.setTransformPart(this.id, "translation", p);
    }
    get rotation(): number[] {
      return h.getTransform(this.id).rotation;
    }
    set rotation(q: number[]) {
      h.setTransformPart(this.id, "rotation", q);
    }
    get worldTransform(): any {
      return h.worldTransform(this.id);
    }
    getComponent(kind: string): any {
      return h.getComponent(this.id, kind);
    }
    setComponent(value: any): void {
      h.setComponent(this.id, value);
    }
    getProperty(name: string): any {
      const v = h.getProperty(this.id, null, name);
      return v === null ? undefined : v;
    }
    setProperty(name: string, value: any): void {
      h.setProperty(this.id, null, name, value);
    }
    hasTag(tag: string): boolean {
      return this.tags.indexOf(tag) >= 0;
    }
    send(name: string, data?: any): void {
      h.send(current, name, data === undefined ? null : data, this.id);
    }
    despawn(): void {
      h.despawn(this.id);
    }
    joint(name: string): Joint | null {
      return h.joint(this.id, name) == null ? null : new Joint(this.id, name);
    }
    joints(): string[] {
      return h.joints(this.id);
    }
    bakedJoint(name: string): any {
      const j = this.joint(name);
      return j == null ? null : j.baked;
    }
    get animation(): Animator {
      return new Animator(this.id);
    }
  }

  class Joint {
    readonly object: number;
    readonly name: string;
    constructor(object: number, name: string) {
      this.object = object;
      this.name = name;
    }
    private get data(): any {
      const d = h.joint(this.object, this.name);
      if (d == null) throw new Error("the joint " + this.name + " is gone");
      return d;
    }
    get kind(): string {
      return this.data.kind;
    }
    get value(): number {
      return this.data.value;
    }
    set value(v: number) {
      h.jointSet(this.object, this.name, v);
    }
    get target(): number | null {
      const t = this.data.target;
      return t === undefined ? null : t;
    }
    get speed(): number {
      return this.data.speed;
    }
    get velocity(): number {
      return this.data.velocity;
    }
    get limits(): number[] | null {
      const l = this.data.limits;
      return l === undefined ? null : l;
    }
    get baked(): any {
      const d = this.data;
      return { name: d.name, kind: d.kind, parent: d.parent, child: d.child, frame: d.frame, limits: d.limits === undefined ? null : d.limits };
    }
    driveTo(target: number, speed?: number): void {
      h.jointDrive(this.object, this.name, target, speed === undefined ? 0 : speed);
    }
    stop(): void {
      h.jointStop(this.object, this.name);
    }
  }

  class Animator {
    readonly object: number;
    constructor(object: number) {
      this.object = object;
    }
    play(clip: string, options?: any): void {
      h.anim(this.object, "play", clip, options == null ? {} : options);
    }
    stop(): void {
      h.anim(this.object, "stop");
    }
    seek(t: number): void {
      h.anim(this.object, "seek", t);
    }
    pause(): void {
      h.anim(this.object, "speed", 0);
    }
    resume(speed?: number): void {
      h.anim(this.object, "speed", speed === undefined ? 1 : speed);
    }
    get speed(): number {
      return h.anim(this.object, "state").speed;
    }
    set speed(s: number) {
      h.anim(this.object, "speed", s);
    }
    get state(): any {
      return h.anim(this.object, "state");
    }
    clips(): string[] {
      return h.anim(this.object, "clips");
    }
  }

  class Self extends GameObject {
    readonly index: number;
    props: any;
    state: any;
    constructor(id: number, index: number, props: any, state: any) {
      super(id);
      this.index = index;
      this.props = props;
      this.state = state;
    }
    getProperty(name: string): any {
      const v = h.getProperty(this.id, this.index, name);
      return v === null ? undefined : v;
    }
    setProperty(name: string, value: any): void {
      h.setProperty(this.id, this.index, name, value);
      this.props[name] = value;
    }
  }

  const handle = (id: number | null): GameObject | null => (id == null ? null : new GameObject(id));
  let current: number | null = null;

  g.world = {
    find: (name: string) => handle(h.find(name)),
    findAll: (tag: string) => h.findAll(tag).map((id: number) => new GameObject(id)),
    get: (id: number) => (h.info(id) == null ? null : new GameObject(id)),
    spawn: (prefab: string, at?: any, parent?: any) => {
      const t = Array.isArray(at) ? { translation: at } : at == null ? {} : at;
      return new GameObject(h.spawn(prefab, t, idOf(parent)));
    },
    despawn: (o: any) => h.despawn(idOf(o)),
    send: (name: string, data?: any, to?: any) => h.send(current, name, data === undefined ? null : data, idOf(to)),
  };
  g.input = {
    action: (name: string) => h.action(name),
    pressed: (name: string) => h.pressed(name),
  };
  const ask = (name: string, data: any) => h.physics(current, name, data);
  g.physics = {
    applyImpulse: (o: any, impulse: number[], point?: number[]) => h.impulse(current, idOf(o), impulse, point === undefined ? null : point),
    applyTorqueImpulse: (o: any, torque: number[]) => ask("physics.torque_impulse", { target: idOf(o), torque: torque }),
    addForce: (o: any, force: number[], point?: number[]) => ask("physics.force", { target: idOf(o), force: force, point: point === undefined ? null : point }),
    setVelocity: (o: any, velocity?: number[] | null, angular?: number[] | null) =>
      ask("physics.set_velocity", { target: idOf(o), velocity: velocity == null ? null : velocity, angular: angular == null ? null : angular }),
    driveJoint: (o: any, joint: string, rate: number, maxForce?: number) =>
      ask("physics.joint", { target: idOf(o), joint: joint, drive: "velocity", value: rate, max_force: maxForce === undefined ? null : maxForce }),
    holdJoint: (o: any, joint: string, value: number, maxForce?: number) =>
      ask("physics.joint", { target: idOf(o), joint: joint, drive: "position", value: value, max_force: maxForce === undefined ? null : maxForce }),
    freeJoint: (o: any, joint: string) => ask("physics.joint", { target: idOf(o), joint: joint, drive: "free" }),
    drive: (o: any, drive: number, steer: number) => ask("physics.vehicle", { target: idOf(o), drive: drive, steer: steer }),
    raycast: (origin: number[], direction: number[], options?: any) => {
      const o = options == null ? {} : options;
      ask("physics.raycast", {
        origin: origin,
        direction: direction,
        max_distance: o.maxDistance === undefined ? null : o.maxDistance,
        exclude: o.exclude === undefined ? null : idOf(o.exclude),
        reply: o.reply === undefined ? null : o.reply,
        tag: o.tag === undefined ? null : o.tag,
      });
    },
  };
  const time = { dt: 0, now: 0, frame: 0 };
  g.time = time;
  g.random = {
    next: () => h.random(),
    range: (lo: number, hi: number) => lo + (hi - lo) * h.random(),
    int: (lo: number, hi: number) => Math.floor(lo + (hi - lo + 1) * h.random()),
  };

  const at = /[ (]script\.ts:(\d+):(\d+)/;
  function failure(hook: string, e: any): any {
    const m = e && typeof e.stack === "string" ? at.exec(e.stack) : null;
    const message = e instanceof Error ? e.name + ": " + e.message : "uncaught thrown value " + String(e);
    return { hook: hook, message: message, line: m ? +m[1] : null, column: m ? +m[2] : null };
  }

  // One step of one module: every object's events, then its onStep. One object's error is its own:
  // the others still run.
  g.__game_drive = function (hooks: any): any {
    const f = h.frame();
    time.dt = f.dt;
    time.now = f.now;
    time.frame = f.frame;
    const out: any[] = [];
    for (const inst of f.instances) {
      const self = new Self(inst.id, inst.index, inst.props, inst.state);
      current = inst.id;
      let error: any = null;
      const call = (hook: string, args: any[]) => {
        const fn = hooks[hook];
        if (error != null || typeof fn !== "function") return;
        try {
          fn.apply(undefined, args);
        } catch (e) {
          error = failure(hook, e);
        }
      };
      if (inst.start) call("onStart", [self]);
      for (const ev of inst.events) {
        if (ev.kind === "collision") call("onCollision", [self, new GameObject(ev.other), ev.impulse]);
        else if (ev.kind === "trigger") call("onTrigger", [self, new GameObject(ev.other)]);
        else if (ev.kind === "message") call("onMessage", [self, ev.name, ev.data, handle(ev.from)]);
      }
      call("onStep", [self, f.dt]);
      let state: any = null;
      try {
        state = JSON.stringify(self.state === undefined ? {} : self.state);
      } catch (e) {
        if (error == null) error = failure("state", e);
      }
      out.push({ id: inst.id, index: inst.index, state: state, error: error });
    }
    current = null;
    return out;
  };
})();
