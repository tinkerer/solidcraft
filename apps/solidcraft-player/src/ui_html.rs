//! The web overlay as HTML: the toolbar (modes, camera, views, transport), the info panel with
//! the selected object's controls, and hotspots. Built from a [`UiModel`] as text, so it is
//! tested natively; the web host puts it in the page and routes its `data-act` attributes back
//! as [`crate::ui::UiAction`]s. Every string from the game is escaped.
use std::fmt::Write as _;

use game_core::{ControlKind, ControlTone};

use crate::camera::Preset;
use crate::ui::{ControlUi, HotspotUi, InfoUi, UiModel, text};

/// The overlay's style sheet (the page needs nothing else for it).
pub const CSS: &str = r#"
#sc-ui{position:fixed;inset:0;pointer-events:none;font:13px/1.35 system-ui,-apple-system,"Segoe UI",sans-serif;color:#e6e9ef;z-index:5;
 --bg:rgba(17,20,27,.82);--line:rgba(255,255,255,.09);--on:#4f8cff;--danger:#e5484d;--primary:#2f9e6f;transition:opacity .4s}
#sc-ui .p{pointer-events:auto;background:var(--bg);backdrop-filter:blur(8px);-webkit-backdrop-filter:blur(8px);border:1px solid var(--line);border-radius:10px;box-shadow:0 6px 24px rgba(0,0,0,.35)}
#sc-ui button{font:inherit;color:inherit;background:rgba(255,255,255,.06);border:1px solid var(--line);border-radius:7px;padding:5px 9px;cursor:pointer;min-height:30px;white-space:nowrap;touch-action:manipulation}
#sc-ui button:hover{background:rgba(255,255,255,.13)}
#sc-ui button.on{background:var(--on);border-color:var(--on);color:#fff}
#sc-ui button.danger{background:var(--danger);border-color:var(--danger);color:#fff;font-weight:600}
#sc-ui button.primary{background:var(--primary);border-color:var(--primary);color:#fff;font-weight:600}
#sc-ui button:disabled{opacity:.4;cursor:default}
#sc-ui .lbl{font-size:11px;text-transform:uppercase;letter-spacing:.06em;opacity:.6;margin-right:4px}
#sc-top{position:absolute;left:12px;right:12px;top:10px;display:flex;gap:8px;align-items:center;pointer-events:none}
#sc-top .p{display:flex;gap:6px;align-items:center;padding:6px;flex-wrap:wrap}
#sc-title{font-weight:600;padding:0 6px}
#sc-fold{margin-left:auto;pointer-events:auto}
#sc-cam{position:absolute;left:12px;top:64px;display:flex;flex-direction:column;gap:8px;padding:8px;max-width:230px}
#sc-cam .row{display:flex;flex-wrap:wrap;gap:5px;align-items:center}
#sc-info{position:absolute;right:12px;top:64px;width:290px;max-height:calc(100% - 170px);overflow:auto;padding:12px}
#sc-info h2{margin:0 0 4px;font-size:16px}
#sc-info .x{float:right;min-height:26px;padding:2px 8px}
#sc-info .desc{opacity:.8;margin:4px 0 8px}
#sc-info .chips{display:flex;flex-wrap:wrap;gap:4px;margin:6px 0}
#sc-info .chip{background:rgba(79,140,255,.22);border-radius:99px;padding:1px 8px;font-size:12px}
#sc-info dl{display:grid;grid-template-columns:auto 1fr;gap:2px 10px;margin:8px 0}
#sc-info dt{opacity:.65}#sc-info dd{margin:0}
#sc-info .ctl{display:flex;flex-direction:column;gap:4px;padding:8px 0;border-top:1px solid var(--line)}
#sc-info .ctl .head{display:flex;justify-content:space-between;gap:8px}
#sc-info .ctl .keys{opacity:.55;font-size:11px}
#sc-info .ctl .row{display:flex;gap:6px;align-items:center;flex-wrap:wrap}
#sc-info input[type=range]{flex:1;min-width:120px}
#sc-info .val{font-variant-numeric:tabular-nums;min-width:64px;text-align:right}
#sc-transport{position:absolute;left:50%;transform:translateX(-50%);bottom:12px;display:flex;gap:6px;align-items:center;padding:6px 8px;width:min(760px,calc(100% - 24px));box-sizing:border-box}
#sc-time{font-variant-numeric:tabular-nums;min-width:92px;text-align:center}
#sc-bar{position:relative;flex:1;min-width:80px;height:30px;display:flex;align-items:center}
#sc-scrub{width:100%;margin:0;accent-color:var(--on)}
#sc-bar .tick{position:absolute;top:2px;width:2px;height:8px;background:#ffd166;border-radius:1px;pointer-events:none}
#sc-bar .tick.rt{background:#8ce99a}
#sc-progress{position:absolute;left:0;bottom:0;height:3px;background:#ffd166;width:0;border-radius:2px}
#sc-caption{position:absolute;left:50%;transform:translateX(-50%);bottom:64px;max-width:80%;padding:6px 14px;border-radius:8px;background:rgba(0,0,0,.55);font-size:15px;text-align:center;display:none}
#sc-hover{position:absolute;left:50%;transform:translateX(-50%);top:58px;padding:3px 10px;border-radius:99px;background:rgba(0,0,0,.5);font-size:12px;display:none}
#sc-spots{position:absolute;inset:0;pointer-events:none}
#sc-spots button{position:absolute;transform:translate(-50%,-50%);pointer-events:auto;box-shadow:0 2px 10px rgba(0,0,0,.5);border-radius:99px;padding:4px 10px;background:rgba(17,20,27,.85)}
#sc-ui.collapsed #sc-cam,#sc-ui.collapsed #sc-info,#sc-ui.collapsed #sc-transport,#sc-ui.collapsed #sc-top .p{display:none}
#sc-ui.idle{opacity:.0}#sc-ui.idle:hover{opacity:1}
#hud{top:64px!important;left:260px!important}
@media (max-width:720px){
 #sc-top{left:6px;right:6px;top:6px}#sc-top .p{flex-wrap:nowrap;overflow-x:auto;max-width:calc(100vw - 60px)}
 #sc-cam{left:6px;right:6px;top:auto;bottom:62px;max-width:none;flex-direction:row;overflow-x:auto;padding:6px}
 #sc-cam .row{flex-wrap:nowrap}
 #sc-info{left:6px;right:6px;width:auto;top:auto;bottom:112px;max-height:42vh}
 #sc-transport{bottom:6px;width:calc(100% - 12px)}
 #sc-caption{bottom:160px}#hud{left:12px!important;top:56px!important;font-size:12px!important}
 #sc-ui button{min-height:36px}
}
"#;

/// `s` safe inside HTML text and double-quoted attributes.
pub fn esc(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            c if c.is_control() => {}
            c => out.push(c),
        }
    }
    out
}

fn on(b: bool) -> &'static str {
    if b { " on" } else { "" }
}

/// `12.3 s` or `1:02.5`.
pub fn clock(t: f64) -> String {
    let t = if t.is_finite() { t.max(0.0) } else { 0.0 };
    if t < 60.0 {
        format!("{t:.1} s")
    } else {
        let m = (t / 60.0).floor();
        format!("{}:{:04.1}", m as u64, t - m * 60.0)
    }
}

/// A control's value as shown.
pub fn value_text(c: &ControlUi) -> String {
    match c.kind {
        ControlKind::Toggle => (if c.value >= 0.5 { text::ON } else { text::OFF }).to_owned(),
        ControlKind::Choice => c.options.get(c.value.max(0.0) as usize).cloned().unwrap_or_default(),
        ControlKind::Button => String::new(),
        ControlKind::Slider | ControlKind::Jog => {
            let digits = if c.step >= 1.0 { 0 } else { 2 };
            if c.unit.is_empty() { format!("{:.*}", digits, c.value) } else { format!("{:.*} {}", digits, c.value, c.unit) }
        }
    }
}

fn tone(t: ControlTone) -> &'static str {
    match t {
        ControlTone::Normal => "",
        ControlTone::Primary => " primary",
        ControlTone::Danger => " danger",
    }
}

/// The whole overlay but the hotspots.
pub fn overlay_html(m: &UiModel) -> String {
    let mut h = String::new();
    // Top: title, modes, fold.
    let _ = write!(h, r#"<div id="sc-top"><div class="p"><span id="sc-title">{}</span>"#, esc(&m.title));
    if m.modes.len() > 1 {
        let _ = write!(h, r#"<span class="lbl" title="{}">{}</span>"#, esc(text::MODE_KEYS), esc(text::MODES));
        for (i, mode) in m.modes.iter().enumerate() {
            let tip = if mode.description.is_empty() { format!("{} ({})", mode.title, i + 1) } else { format!("{} ({})", mode.description, i + 1) };
            let _ = write!(h, r#"<button class="mode{}" data-act="mode:{i}" title="{}">{}</button>"#, on(i == m.mode), esc(&tip), esc(&mode.title));
        }
    }
    let fold = if m.collapsed { text::SHOW_TOOLBAR } else { text::HIDE_TOOLBAR };
    let _ = write!(
        h,
        r#"</div><button id="sc-fold" class="p" data-act="toolbar" title="{}" aria-label="{}">{}</button></div>"#,
        esc(fold),
        esc(fold),
        if m.collapsed { "☰" } else { "✕" }
    );
    h.push_str(r#"<div id="sc-hover"></div>"#);
    // Camera.
    let c = &m.camera;
    h.push_str(r#"<div id="sc-cam" class="p"><div class="row"><span class="lbl">"#);
    h.push_str(&esc(text::CAMERA));
    h.push_str("</span>");
    let free_tip = if c.free_allowed { text::FREE_CAMERA } else { text::FREE_CAMERA_LOCKED };
    let _ = write!(
        h,
        r#"<button class="cam{}" data-act="cam:free" title="{}"{}>{}</button>"#,
        on(c.source == "free"),
        esc(free_tip),
        if c.free_allowed { "" } else { " disabled" },
        esc(text::FREE_CAMERA)
    );
    for cam in &c.cameras {
        let _ = write!(
            h,
            r#"<button class="cam{}" data-act="cam:game:{}">{}</button>"#,
            on(c.game_camera == Some(cam.object)),
            cam.object,
            esc(&cam.name)
        );
    }
    if !c.cameras.is_empty() {
        let _ = write!(h, r#"<button data-act="cam:cycle" title="{}">⟳</button>"#, esc(text::NEXT_CAMERA));
    }
    h.push_str("</div>");
    if c.free_allowed {
        let _ = write!(h, r#"<div class="row"><span class="lbl">{}</span>"#, esc(text::VIEWS));
        for p in Preset::ALL {
            let _ = write!(h, r#"<button data-act="preset:{}">{}</button>"#, p.name(), esc(text::preset(p)));
        }
        h.push_str("</div>");
    }
    if !c.bookmarks.is_empty() {
        h.push_str(r#"<div class="row">"#);
        for b in &c.bookmarks {
            let _ = write!(h, r#"<button class="bm" data-act="bm:{}">★ {}</button>"#, esc(&b.name), esc(&b.title));
        }
        h.push_str("</div>");
    }
    if c.free_allowed {
        let follow = if c.following { text::STOP_FOLLOWING } else { text::FOLLOW };
        let _ = write!(
            h,
            r#"<div class="row"><button data-act="focus" title="{}">◎</button><button data-act="home" title="{}">⤢</button><button id="sc-follow" class="{}" data-act="follow" title="{}"{}>⌖</button></div>"#,
            esc(text::FOCUS),
            esc(text::FRAME_ALL),
            on(c.following).trim(),
            esc(follow),
            if m.info.is_some() { "" } else { " disabled" }
        );
    }
    h.push_str("</div>");
    // Info panel.
    if let Some(i) = &m.info {
        h.push_str(&info_html(i));
    }
    // Caption and transport.
    h.push_str(r#"<div id="sc-caption"></div>"#);
    h.push_str(&transport_html(m));
    h.push_str(r#"<div id="sc-spots"></div>"#);
    h
}

fn transport_html(m: &UiModel) -> String {
    let t = &m.transport;
    let mut h = String::from(r#"<div id="sc-transport" class="p">"#);
    let _ = write!(h, r#"<button data-act="back" title="{}">⏮</button>"#, esc(text::STEP_BACK));
    let _ = write!(
        h,
        r#"<button id="sc-play" data-act="play" title="{}">{}</button>"#,
        esc(if t.paused { text::PLAY } else { text::PAUSE }),
        if t.paused { "▶" } else { "⏸" }
    );
    let _ = write!(h, r#"<button data-act="step" title="{}">⏭</button>"#, esc(text::STEP));
    let _ = write!(
        h,
        r#"<button data-act="speed:-" title="{s}">−</button><button id="sc-speed" data-act="speed:1" title="{s}">{:.2}×</button><button data-act="speed:+" title="{s}">+</button>"#,
        t.speed,
        s = esc(text::SPEED)
    );
    if let Some(d) = t.duration {
        let _ = write!(h, r#"<button id="sc-loop" class="{}" data-act="loop" title="{}">⟲</button>"#, on(t.looping).trim(), esc(text::LOOP));
        let _ = write!(h, r#"<button data-act="marker:prev" title="PageUp">⇤</button>"#);
        let _ = write!(
            h,
            r#"<div id="sc-bar"><input id="sc-scrub" type="range" min="0" max="{d}" step="any" value="{}" data-act="seek" aria-label="{}">"#,
            t.time.min(d),
            esc(text::TIMELINE)
        );
        for mk in &t.markers {
            let left = if d > 0.0 { (mk.time / d * 100.0).clamp(0.0, 100.0) } else { 0.0 };
            let _ = write!(
                h,
                r#"<span class="tick{}" style="left:{left:.3}%" title="{} · {}"></span>"#,
                if mk.runtime { " rt" } else { "" },
                esc(&mk.label),
                clock(mk.time)
            );
        }
        h.push_str(r#"<span id="sc-progress"></span></div>"#);
        let _ = write!(h, r#"<button data-act="marker:next" title="PageDown">⇥</button>"#);
    } else {
        h.push_str(r#"<div id="sc-bar"><span id="sc-progress"></span></div>"#);
    }
    let _ = write!(h, r#"<span id="sc-time">{}</span></div>"#, esc(&clock(t.time)));
    h
}

fn info_html(i: &InfoUi) -> String {
    let mut h = String::new();
    let _ = write!(
        h,
        r#"<div id="sc-info" class="p" data-object="{}"><button class="x" data-act="select:none" title="{}">✕</button><h2>{}</h2>"#,
        i.object,
        esc(text::CLOSE),
        esc(&i.title)
    );
    if i.title != i.name {
        let _ = write!(h, r#"<div class="desc">{}</div>"#, esc(&i.name));
    }
    if !i.description.is_empty() {
        let _ = write!(h, r#"<div class="desc">{}</div>"#, esc(&i.description));
    }
    if !i.labels.is_empty() {
        h.push_str(r#"<div class="chips">"#);
        for l in &i.labels {
            let _ = write!(h, r#"<span class="chip">{}</span>"#, esc(l));
        }
        h.push_str("</div>");
    }
    if !i.fields.is_empty() {
        h.push_str("<dl>");
        for (k, v) in &i.fields {
            let _ = write!(h, "<dt>{}</dt><dd>{}</dd>", esc(k), esc(v));
        }
        h.push_str("</dl>");
    }
    if !i.controls.is_empty() {
        let _ = write!(h, r#"<div class="lbl">{}</div>"#, esc(text::CONTROLS));
    }
    for c in &i.controls {
        h.push_str(&control_html(i.object, c));
    }
    h.push_str("</div>");
    h
}

/// `data-val` marks elements whose value the host refreshes every frame.
fn control_html(object: u64, c: &ControlUi) -> String {
    let key = format!("{object}:{}", esc(&c.id));
    let mut h = format!(
        r#"<div class="ctl"><div class="head"><span>{}</span><span class="keys">{}</span></div><div class="row">"#,
        esc(&c.label),
        esc(&c.keys)
    );
    match c.kind {
        ControlKind::Button => {
            let _ = write!(h, r#"<button class="use{}" data-act="use:{key}">{}</button>"#, tone(c.tone), esc(&c.label));
        }
        ControlKind::Toggle => {
            let _ = write!(
                h,
                r#"<button class="use{}" data-act="use:{key}" data-val="{key}" data-kind="toggle" data-value="{}">{}</button>"#,
                on(c.value >= 0.5),
                if c.value >= 0.5 { 0 } else { 1 },
                esc(&value_text(c))
            );
        }
        ControlKind::Slider => {
            let step = if c.step > 0.0 { c.step.to_string() } else { "any".to_owned() };
            let _ = write!(
                h,
                r#"<input type="range" min="{}" max="{}" step="{step}" value="{}" data-act="use:{key}" data-val="{key}" aria-label="{}"><span class="val" data-valtext="{key}">{}</span>"#,
                c.min,
                c.max,
                c.value,
                esc(&c.label),
                esc(&value_text(c))
            );
        }
        ControlKind::Jog => {
            let _ = write!(
                h,
                r#"<button class="jog" data-jog="jog:{key}:-">◀</button><span class="val" data-valtext="{key}">{}</span><button class="jog" data-jog="jog:{key}:+">▶</button>"#,
                esc(&value_text(c))
            );
        }
        ControlKind::Choice => {
            for (n, o) in c.options.iter().enumerate() {
                let _ = write!(
                    h,
                    r#"<button class="choice{}" data-act="use:{key}" data-value="{n}" data-choice="{key}">{}</button>"#,
                    on((c.value - n as f64).abs() < 0.5),
                    esc(o)
                );
            }
        }
    }
    h.push_str("</div></div>");
    h
}

/// The hotspots, placed by the host each frame (`left`/`top` as percentages of the view).
pub fn hotspots_html(spots: &[HotspotUi]) -> String {
    let mut h = String::new();
    for s in spots {
        let key = format!("{}:{}", s.object, esc(&s.control));
        let style = format!("left:{:.3}%;top:{:.3}%", s.x * 100.0, s.y * 100.0);
        match s.kind {
            ControlKind::Jog => {
                let _ = write!(
                    h,
                    r#"<button class="spot" style="{style}" data-jog="jog:{key}:+" title="{}">⟳ {}</button>"#,
                    esc(&s.label),
                    esc(&s.label)
                );
            }
            ControlKind::Toggle => {
                let _ = write!(
                    h,
                    r#"<button class="spot{}" style="{style}" data-act="use:{key}" data-value="{}">{}</button>"#,
                    on(s.value >= 0.5),
                    if s.value >= 0.5 { 0 } else { 1 },
                    esc(&s.label)
                );
            }
            _ => {
                let _ = write!(h, r#"<button class="spot{}" style="{style}" data-act="use:{key}">{}</button>"#, tone(s.tone), esc(&s.label));
            }
        }
    }
    h
}

/// A key for the hotspot set (rebuilt when it changes; moved every frame otherwise).
pub fn hotspots_key(spots: &[HotspotUi]) -> String {
    spots.iter().map(|s| format!("{}:{}:{}", s.object, s.control, s.value >= 0.5)).collect::<Vec<_>>().join(",")
}
