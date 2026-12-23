//! Read-only scene visualization.
//!
//! The first viewport is deliberately renderer-free: it emits deterministic
//! SVG/HTML from a scene snapshot. A GPU/glTF backend can replace the drawing
//! layer without giving the viewer any write path into the executor.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write;
use std::sync::{Arc, Mutex, mpsc::Receiver};

use bevy::asset::LoadState;
use bevy::input::mouse::{AccumulatedMouseMotion, AccumulatedMouseScroll};
use bevy::light::PointLight;
use bevy::prelude::*;
use fugue_lang_library::scene::{ScenePropertySnapshot, SceneSnapshot};

const WIDTH: f64 = 720.0;
const HEIGHT: f64 = 480.0;
const MARGIN: f64 = 48.0;

fn role_label(id: &str) -> &'static str {
    if id.contains("virtual") {
        "virtual"
    } else if id.contains("physical") {
        "physical"
    } else {
        ""
    }
}

fn format_property_value(value: Option<&fugue_lang_core::ir::Value>) -> String {
    match value {
        None => "absent".to_owned(),
        Some(fugue_lang_core::ir::Value::Unit) => "()".to_owned(),
        Some(fugue_lang_core::ir::Value::Bool(value)) => value.to_string(),
        Some(fugue_lang_core::ir::Value::I64(value)) => value.to_string(),
        Some(fugue_lang_core::ir::Value::F64(value)) => format!("{value:.4}"),
        Some(fugue_lang_core::ir::Value::String(value)) => format!("\"{value}\""),
        Some(fugue_lang_core::ir::Value::Duration(value)) => format!("{}ns", value.as_nanos()),
    }
}

fn scene_status_text(scene: &SceneSnapshot) -> String {
    let mut text = format!("scene: {}\n", scene.scene_id);
    for object in &scene.objects {
        let role = role_label(&object.id);
        if role.is_empty() {
            text.push_str(&format!("{} [{}]\n", object.id, object.schema));
        } else {
            text.push_str(&format!("{} ({role}) [{}]\n", object.id, object.schema));
        }
        for property in &object.properties {
            text.push_str(&format!(
                "  {}.{} = {}\n",
                object.id,
                property.name,
                format_property_value(property.value.as_ref())
            ));
        }
    }
    text
}

pub fn render_svg(snapshot: &SceneSnapshot) -> String {
    let bounds = Bounds::from(snapshot);
    let mut svg = String::new();
    let _ = writeln!(
        svg,
        r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 {WIDTH} {HEIGHT}" role="img" aria-label="Fugue scene {}">"##,
        escape(&snapshot.scene_id)
    );
    let _ = writeln!(
        svg,
        r##"<rect width="{WIDTH}" height="{HEIGHT}" fill="#111820"/>"##
    );
    let _ = writeln!(
        svg,
        r##"<text x="{MARGIN}" y="28" fill="#e8eef5" font-family="sans-serif" font-size="16">scene: {}</text>"##,
        escape(&snapshot.scene_id)
    );
    for object in &snapshot.objects {
        if object.parent.is_empty() {
            continue;
        }
        if let Some(parent) = snapshot
            .objects
            .iter()
            .find(|candidate| candidate.id == object.parent)
        {
            let (x1, y1) = bounds.map(parent.position.0, parent.position.1);
            let (x2, y2) = bounds.map(object.position.0, object.position.1);
            let _ = writeln!(
                svg,
                r##"<line x1="{x1:.2}" y1="{y1:.2}" x2="{x2:.2}" y2="{y2:.2}" stroke="#3b4a5a" stroke-width="1"/>"##
            );
        }
    }
    for object in &snapshot.objects {
        let (x, y) = bounds.map(object.position.0, object.position.1);
        let _ = writeln!(
            svg,
            r##"<circle cx="{x:.2}" cy="{y:.2}" r="7" fill="#52c7b8" stroke="#e8eef5" stroke-width="2"/>"##
        );
        let role = role_label(&object.id);
        let role = if role.is_empty() {
            String::new()
        } else {
            format!(" ({role})")
        };
        let _ = writeln!(
            svg,
            r##"<text x="{:.2}" y="{:.2}" fill="#e8eef5" font-family="sans-serif" font-size="12">{}{} <tspan fill="#91a4b7">{}</tspan></text>"##,
            x + 12.0,
            y - 10.0,
            escape(&object.id),
            role,
            escape(&object.schema)
        );
        let _ = writeln!(
            svg,
            r##"<text x="{:.2}" y="{:.2}" fill="#91a4b7" font-family="sans-serif" font-size="10">({:.2}, {:.2}, {:.2})</text>"##,
            x + 12.0,
            y + 5.0,
            object.position.0,
            object.position.1,
            object.position.2
        );
        for (index, property) in object.properties.iter().enumerate() {
            let _ = writeln!(
                svg,
                r##"<text x="{:.2}" y="{:.2}" fill="#91a4b7" font-family="sans-serif" font-size="9">{} = {}</text>"##,
                x + 12.0,
                y + 18.0 + index as f64 * 11.0,
                escape(&property.name),
                escape(&format_property_value(property.value.as_ref()))
            );
        }
    }
    let _ = writeln!(svg, "</svg>");
    svg
}

pub fn render_html(snapshot: &SceneSnapshot) -> String {
    format!(
        "<!doctype html>\n<html><head><meta charset=\"utf-8\"><title>Fugue scene {}</title></head><body style=\"margin:0;background:#111820\">{}</body></html>\n",
        escape(&snapshot.scene_id),
        render_svg(snapshot)
    )
}

/// Bevy resource holding the snapshot currently displayed.
#[derive(Resource, Clone, Debug)]
pub struct DisplayedScene(pub SceneSnapshot);

/// Live-feed sequence and gap state. Static scenes keep the default.
#[derive(Resource, Clone, Copy, Debug, Default)]
pub struct SceneFeedHealth {
    pub sequence: u64,
    pub gaps: u64,
    pub stale: bool,
    initialized: bool,
}

/// Stable Fugue object identity attached to a Bevy entity.
#[derive(Component, Clone, Debug, PartialEq, Eq)]
pub struct SceneObjectId(pub String);

/// Latest property names, ports and committed values for one object.
#[derive(Component, Clone, Debug, Default)]
pub struct SceneObjectProperties(pub Vec<ScenePropertySnapshot>);

/// Optional glTF/GLB asset attached to an object.
#[derive(Component, Clone, Debug, Default)]
pub struct SceneGeometry(pub String);

#[derive(Component)]
struct GeometryLoaded;

#[derive(Component)]
struct HudText;

/// Orbit/pan/zoom state for the viewer camera.
#[derive(Resource, Debug)]
struct CameraRig {
    target: Vec3,
    yaw: f32,
    pitch: f32,
    distance: f32,
    initialized: bool,
}

impl Default for CameraRig {
    fn default() -> Self {
        Self {
            target: Vec3::new(0.0, -2.0, 3.0),
            yaw: -0.785,
            pitch: 0.6,
            distance: 15.0,
            initialized: false,
        }
    }
}

impl CameraRig {
    fn transform(&self) -> Transform {
        let horizontal = self.distance * self.pitch.cos();
        let offset = Vec3::new(
            horizontal * self.yaw.cos(),
            horizontal * self.yaw.sin(),
            self.distance * self.pitch.sin(),
        );
        // Scene positions are +Z up, so the camera must use Z as its up axis.
        Transform::from_translation(self.target + offset).looking_at(self.target, Vec3::Z)
    }
}

fn setup_hud(mut commands: Commands) {
    commands
        .spawn((
            Node {
                position_type: PositionType::Absolute,
                left: px(12.0),
                top: px(12.0),
                padding: UiRect::all(px(8.0)),
                ..default()
            },
            BackgroundColor(Color::srgba(0.04, 0.07, 0.10, 0.82)),
        ))
        .with_children(|parent| {
            parent.spawn((
                Text::new(
                    "scene: waiting\ncontrols: drag orbit / right-drag pan / wheel zoom / F refit",
                ),
                TextFont::from_font_size(13.0),
                TextColor(Color::srgb(0.91, 0.94, 0.97)),
                HudText,
            ));
        });
}

fn update_hud(
    scene: Res<DisplayedScene>,
    health: Res<SceneFeedHealth>,
    mut hud: Query<&mut Text, With<HudText>>,
) {
    let text = format!(
        "{}\nstream: sequence={} gaps={} stale={}\ncontrols: drag orbit / right-drag pan / wheel zoom / F refit",
        scene_status_text(&scene.0),
        health.sequence,
        health.gaps,
        if health.stale { "yes" } else { "no" }
    );
    for mut label in &mut hud {
        label.0 = text.clone();
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum GeometryStatus {
    #[default]
    Missing,
    Loading,
    Loaded,
    Failed,
}

#[derive(Component, Clone, Debug, Default)]
pub struct SceneGeometryState(pub GeometryStatus);

/// Plugin that mirrors scene snapshots into stable Bevy entities.
pub struct FugueVizPlugin {
    snapshot: SceneSnapshot,
}

impl FugueVizPlugin {
    pub fn new(snapshot: SceneSnapshot) -> Self {
        Self { snapshot }
    }
}

impl Plugin for FugueVizPlugin {
    fn build(&self, app: &mut App) {
        app.insert_resource(DisplayedScene(self.snapshot.clone()))
            .init_resource::<SceneFeedHealth>()
            .add_systems(Update, sync_scene_objects);
    }
}

fn sync_scene_objects(
    mut commands: Commands,
    scene: Res<DisplayedScene>,
    mut objects: Query<(
        Entity,
        &SceneObjectId,
        &mut Transform,
        &mut SceneObjectProperties,
        &mut SceneGeometry,
        &mut SceneGeometryState,
    )>,
) {
    let mut entities = objects
        .iter()
        .map(|(entity, id, _, _, _, _)| (id.0.clone(), entity))
        .collect::<BTreeMap<_, _>>();
    let mut seen = BTreeSet::new();
    for object in &scene.0.objects {
        seen.insert(object.id.clone());
        let translation = Vec3::new(
            object.position.0 as f32,
            object.position.1 as f32,
            object.position.2 as f32,
        );
        if let Some(entity) = entities.get(&object.id).copied() {
            if let Ok((_, _, mut transform, mut properties, mut geometry, mut status)) =
                objects.get_mut(entity)
            {
                transform.translation = translation;
                properties.0 = object.properties.clone();
                if geometry.0 != object.geometry {
                    status.0 = if object.geometry.is_empty() {
                        GeometryStatus::Missing
                    } else {
                        GeometryStatus::Loading
                    };
                }
                geometry.0 = object.geometry.clone();
            }
        } else {
            let entity = commands
                .spawn((
                    SceneObjectId(object.id.clone()),
                    Transform::from_translation(translation),
                    SceneObjectProperties(object.properties.clone()),
                    SceneGeometry(object.geometry.clone()),
                    SceneGeometryState(if object.geometry.is_empty() {
                        GeometryStatus::Missing
                    } else {
                        GeometryStatus::Loading
                    }),
                ))
                .id();
            entities.insert(object.id.clone(), entity);
        }
    }
    for (entity, id, _, _, _, _) in objects.iter() {
        if !seen.contains(&id.0) {
            commands.entity(entity).despawn();
        }
    }
}

/// Live snapshot channel consumed by the Bevy feed system.
#[derive(Resource)]
pub struct SceneFeed(Arc<Mutex<Receiver<SceneSnapshot>>>);

/// Plugin that drains a snapshot channel into `DisplayedScene`.
pub struct FugueLiveFeedPlugin {
    receiver: Arc<Mutex<Receiver<SceneSnapshot>>>,
}

impl FugueLiveFeedPlugin {
    pub fn new(receiver: Receiver<SceneSnapshot>) -> Self {
        Self {
            receiver: Arc::new(Mutex::new(receiver)),
        }
    }
}

impl Plugin for FugueLiveFeedPlugin {
    fn build(&self, app: &mut App) {
        app.insert_resource(SceneFeed(self.receiver.clone()))
            .add_systems(Update, apply_scene_feed);
    }
}

fn apply_scene_feed(
    feed: Res<SceneFeed>,
    mut scene: ResMut<DisplayedScene>,
    mut health: ResMut<SceneFeedHealth>,
) {
    let Ok(receiver) = feed.0.lock() else {
        return;
    };
    while let Ok(snapshot) = receiver.try_recv() {
        if health.initialized {
            if snapshot.sequence > health.sequence.saturating_add(1) {
                health.gaps += 1;
                health.stale = true;
            } else if snapshot.sequence == health.sequence.saturating_add(1) {
                health.stale = false;
            } else if snapshot.sequence < health.sequence {
                health.stale = true;
            }
        } else {
            health.initialized = true;
        }
        health.sequence = snapshot.sequence;
        scene.0 = snapshot;
    }
}

/// Renderer systems used by the interactive viewer.
struct FugueRenderPlugin;

impl Plugin for FugueRenderPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<CameraRig>()
            .add_systems(Startup, (setup_camera, setup_hud))
            .add_systems(
                Update,
                (
                    fit_camera,
                    camera_controls,
                    draw_scene,
                    load_geometries,
                    update_geometry_status,
                    update_hud,
                ),
            );
    }
}

fn setup_camera(mut commands: Commands) {
    commands.spawn((
        Camera3d::default(),
        Transform::from_xyz(10.0, -10.0, 10.0).looking_at(Vec3::new(0.0, -2.0, 3.0), Vec3::Y),
    ));
    commands.spawn((
        PointLight {
            intensity: 1_000_000.0,
            ..PointLight::default()
        },
        Transform::from_xyz(4.0, 8.0, 8.0),
    ));
}

fn fit_camera(
    scene: Res<DisplayedScene>,
    keys: Res<ButtonInput<KeyCode>>,
    mut rig: ResMut<CameraRig>,
    mut camera: Query<&mut Transform, With<Camera3d>>,
) {
    if rig.initialized && !keys.just_pressed(KeyCode::KeyF) {
        return;
    }
    let Some((min, max)) = scene_bounds(&scene.0) else {
        return;
    };
    let center = (min + max) * 0.5;
    let extent = (max - min).length().max(2.0);
    rig.target = center;
    rig.distance = extent.max(4.0) * 1.6;
    rig.initialized = true;
    if let Ok(mut transform) = camera.single_mut() {
        *transform = rig.transform();
    }
}

fn camera_controls(
    buttons: Res<ButtonInput<MouseButton>>,
    motion: Res<AccumulatedMouseMotion>,
    scroll: Res<AccumulatedMouseScroll>,
    mut rig: ResMut<CameraRig>,
    mut camera: Query<&mut Transform, With<Camera3d>>,
) {
    let delta = motion.delta;
    let mut changed = false;
    if buttons.pressed(MouseButton::Left) && delta != Vec2::ZERO {
        rig.yaw -= delta.x * 0.006;
        rig.pitch = (rig.pitch + delta.y * 0.006).clamp(-1.45, 1.45);
        changed = true;
    } else if (buttons.pressed(MouseButton::Right) || buttons.pressed(MouseButton::Middle))
        && delta != Vec2::ZERO
    {
        let view = rig.transform();
        let forward = (rig.target - view.translation).normalize_or_zero();
        let right = forward.cross(Vec3::Z).normalize_or_zero();
        let up = right.cross(forward).normalize_or_zero();
        let scale = rig.distance * 0.0015;
        rig.target -= right * delta.x * scale;
        rig.target += up * delta.y * scale;
        changed = true;
    }
    if scroll.delta.y != 0.0 {
        rig.distance = (rig.distance * (-scroll.delta.y * 0.12).exp()).clamp(0.5, 500.0);
        changed = true;
    }
    if changed && let Ok(mut transform) = camera.single_mut() {
        *transform = rig.transform();
    }
}

fn scene_bounds(scene: &SceneSnapshot) -> Option<(Vec3, Vec3)> {
    let mut min = Vec3::splat(f32::INFINITY);
    let mut max = Vec3::splat(f32::NEG_INFINITY);
    for object in &scene.objects {
        let point = Vec3::new(
            object.position.0 as f32,
            object.position.1 as f32,
            object.position.2 as f32,
        );
        min = min.min(point);
        max = max.max(point);
    }
    min.is_finite().then_some((min, max))
}

#[allow(clippy::type_complexity)]
fn draw_scene(
    mut gizmos: Gizmos,
    scene: Res<DisplayedScene>,
    objects: Query<
        (
            &Transform,
            Option<&SceneObjectProperties>,
            Option<&SceneGeometryState>,
        ),
        With<SceneObjectId>,
    >,
) {
    if let Some((min, max)) = scene_bounds(&scene.0) {
        let floor = min.z.min(0.0) - 0.2;
        let step = ((max.x - min.x).max(max.y - min.y) / 8.0).max(1.0);
        let start_x = (min.x / step).floor() * step - step;
        let end_x = (max.x / step).ceil() * step + step;
        let start_y = (min.y / step).floor() * step - step;
        let end_y = (max.y / step).ceil() * step + step;
        let grid = Color::srgba(0.28, 0.36, 0.44, 0.45);
        let mut x = start_x;
        while x <= end_x {
            gizmos.line(
                Vec3::new(x, start_y, floor),
                Vec3::new(x, end_y, floor),
                grid,
            );
            x += step;
        }
        let mut y = start_y;
        while y <= end_y {
            gizmos.line(
                Vec3::new(start_x, y, floor),
                Vec3::new(end_x, y, floor),
                grid,
            );
            y += step;
        }
        gizmos.line(Vec3::ZERO, Vec3::X * 2.0, Color::srgb(0.9, 0.25, 0.25));
        gizmos.line(Vec3::ZERO, Vec3::Y * 2.0, Color::srgb(0.25, 0.9, 0.35));
        gizmos.line(Vec3::ZERO, Vec3::Z * 2.0, Color::srgb(0.25, 0.45, 0.95));
    }
    for (transform, properties, geometry) in &objects {
        let position = transform.translation.truncate() * 40.0;
        let intensity = properties
            .and_then(|properties| {
                properties
                    .0
                    .iter()
                    .find_map(|property| match property.value {
                        Some(fugue_lang_core::ir::Value::F64(value)) => Some(value.clamp(0.0, 1.0)),
                        _ => None,
                    })
            })
            .unwrap_or(0.5);
        let color = match geometry.map(|geometry| geometry.0) {
            Some(GeometryStatus::Failed) => Color::srgb(0.95, 0.2, 0.2),
            Some(GeometryStatus::Missing) => Color::srgb(0.55, 0.55, 0.55),
            _ => Color::srgb(
                0.32 + intensity as f32 * 0.5,
                0.78 - intensity as f32 * 0.2,
                0.72,
            ),
        };
        gizmos.circle_2d(position, 8.0 + intensity as f32 * 8.0, color);
    }
}

fn load_geometries(
    mut commands: Commands,
    asset_server: Res<AssetServer>,
    mut objects: Query<(Entity, &SceneGeometry, &mut SceneGeometryState), Without<GeometryLoaded>>,
) {
    for (entity, geometry, mut status) in &mut objects {
        if geometry.0.is_empty() {
            status.0 = GeometryStatus::Missing;
            commands.entity(entity).insert(GeometryLoaded);
            continue;
        }
        let handle = asset_server.load(format!("{}#Scene0", geometry.0));
        status.0 = GeometryStatus::Loading;
        commands
            .entity(entity)
            .insert((WorldAssetRoot(handle), GeometryLoaded));
    }
}

fn update_geometry_status(
    asset_server: Res<AssetServer>,
    mut objects: Query<(&WorldAssetRoot, &mut SceneGeometryState)>,
) {
    for (root, mut status) in &mut objects {
        status.0 = match asset_server.get_load_state(&root.0) {
            Some(LoadState::Loaded) => GeometryStatus::Loaded,
            Some(LoadState::Failed(_)) => GeometryStatus::Failed,
            _ => GeometryStatus::Loading,
        };
    }
}

/// Run the Bevy viewport until the user closes the window.
pub fn run(snapshot: SceneSnapshot, asset_root: Option<String>) {
    viewer_plugins(asset_root)
        .add_plugins(FugueVizPlugin::new(snapshot))
        .add_plugins(FugueRenderPlugin)
        .run();
}

/// Run the Bevy viewport against a live snapshot channel.
pub fn run_live(
    snapshot: SceneSnapshot,
    receiver: Receiver<SceneSnapshot>,
    asset_root: Option<String>,
) {
    viewer_plugins(asset_root)
        .add_plugins(FugueVizPlugin::new(snapshot))
        .add_plugins(FugueLiveFeedPlugin::new(receiver))
        .add_plugins(FugueRenderPlugin)
        .run();
}

fn viewer_plugins(asset_root: Option<String>) -> App {
    let mut plugins = DefaultPlugins.set(WindowPlugin {
        primary_window: Some(Window {
            title: "Fugue scene".to_owned(),
            resolution: (1024, 768).into(),
            ..Window::default()
        }),
        ..WindowPlugin::default()
    });
    if let Some(root) = asset_root {
        plugins = plugins.set(AssetPlugin {
            file_path: root,
            ..AssetPlugin::default()
        });
    }
    let mut app = App::new();
    app.add_plugins(plugins);
    app
}

struct Bounds {
    min_x: f64,
    max_x: f64,
    min_y: f64,
    max_y: f64,
}

impl Bounds {
    fn from(snapshot: &SceneSnapshot) -> Self {
        let mut bounds = Self {
            min_x: f64::INFINITY,
            max_x: f64::NEG_INFINITY,
            min_y: f64::INFINITY,
            max_y: f64::NEG_INFINITY,
        };
        for object in &snapshot.objects {
            bounds.min_x = bounds.min_x.min(object.position.0);
            bounds.max_x = bounds.max_x.max(object.position.0);
            bounds.min_y = bounds.min_y.min(object.position.1);
            bounds.max_y = bounds.max_y.max(object.position.1);
        }
        if !bounds.min_x.is_finite() {
            bounds = Self {
                min_x: -1.0,
                max_x: 1.0,
                min_y: -1.0,
                max_y: 1.0,
            };
        }
        bounds
    }

    fn map(&self, x: f64, y: f64) -> (f64, f64) {
        let width = (self.max_x - self.min_x).max(1.0);
        let height = (self.max_y - self.min_y).max(1.0);
        let inner_width = WIDTH - 2.0 * MARGIN;
        let inner_height = HEIGHT - 2.0 * MARGIN;
        (
            MARGIN + (x - self.min_x) / width * inner_width,
            HEIGHT - MARGIN - (y - self.min_y) / height * inner_height,
        )
    }
}

fn escape(value: &str) -> String {
    let mut output = String::with_capacity(value.len());
    for character in value.chars() {
        match character {
            '&' => output.push_str("&amp;"),
            '<' => output.push_str("&lt;"),
            '>' => output.push_str("&gt;"),
            '"' => output.push_str("&quot;"),
            '\'' => output.push_str("&#39;"),
            other => output.push(other),
        }
    }
    output
}

#[cfg(test)]
mod tests {
    use super::*;
    use fugue_lang_library::scene::SceneObjectSnapshot;

    #[test]
    fn svg_contains_objects_and_labels() {
        let snapshot = SceneSnapshot {
            scene_id: "stage".to_owned(),
            sequence: 0,
            objects: vec![SceneObjectSnapshot {
                id: "spot".to_owned(),
                schema: "lighting.moving_head@1".to_owned(),
                parent: String::new(),
                geometry: String::new(),
                position: (1.0, 2.0, 3.0),
                properties: Vec::new(),
            }],
        };
        let svg = render_svg(&snapshot);
        assert!(svg.contains("<svg"));
        assert!(svg.contains("spot"));
        assert!(svg.contains("lighting.moving_head@1"));
    }

    #[test]
    fn svg_and_status_text_show_desired_and_measured_values() {
        let snapshot = SceneSnapshot {
            scene_id: "stage".to_owned(),
            sequence: 0,
            objects: vec![
                SceneObjectSnapshot {
                    id: "virtual_head".to_owned(),
                    schema: "lighting.moving_head@1".to_owned(),
                    parent: String::new(),
                    geometry: String::new(),
                    position: (0.0, 0.0, 1.0),
                    properties: vec![ScenePropertySnapshot {
                        name: "measured_pan".to_owned(),
                        port: "head.measured_pan".to_owned(),
                        value: Some(fugue_lang_core::ir::Value::F64(0.5)),
                        tag: None,
                    }],
                },
                SceneObjectSnapshot {
                    id: "physical_head".to_owned(),
                    schema: "lighting.sacn_fixture@1".to_owned(),
                    parent: String::new(),
                    geometry: String::new(),
                    position: (1.0, 0.0, 1.0),
                    properties: vec![ScenePropertySnapshot {
                        name: "desired_pan".to_owned(),
                        port: "fixture.pan".to_owned(),
                        value: Some(fugue_lang_core::ir::Value::F64(0.75)),
                        tag: None,
                    }],
                },
            ],
        };
        let svg = render_svg(&snapshot);
        assert!(svg.contains("virtual"), "{svg}");
        assert!(svg.contains("physical"), "{svg}");
        assert!(svg.contains("desired_pan"), "{svg}");
        assert!(svg.contains("measured_pan"), "{svg}");
        let status = scene_status_text(&snapshot);
        assert!(status.contains("virtual_head (virtual)"), "{status}");
        assert!(status.contains("physical_head (physical)"), "{status}");
        assert!(status.contains("0.7500"), "{status}");
    }

    #[test]
    fn bevy_plugin_spawns_updates_and_removes_objects() {
        let snapshot = SceneSnapshot {
            scene_id: "stage".to_owned(),
            sequence: 0,
            objects: vec![
                SceneObjectSnapshot {
                    id: "stage".to_owned(),
                    schema: "spatial.group@1".to_owned(),
                    parent: String::new(),
                    geometry: String::new(),
                    position: (0.0, 0.0, 0.0),
                    properties: Vec::new(),
                },
                SceneObjectSnapshot {
                    id: "spot".to_owned(),
                    schema: "lighting.moving_head@1".to_owned(),
                    parent: "stage".to_owned(),
                    geometry: "models/spot.glb".to_owned(),
                    position: (1.0, 2.0, 3.0),
                    properties: Vec::new(),
                },
            ],
        };
        let mut app = App::new();
        app.add_plugins(MinimalPlugins)
            .add_plugins(FugueVizPlugin::new(snapshot.clone()));
        app.update();
        let mut query = app.world_mut().query::<(&SceneObjectId, &Transform)>();
        let objects = query
            .iter(app.world())
            .map(|(id, transform)| (id.0.clone(), transform.translation))
            .collect::<Vec<_>>();
        assert_eq!(objects.len(), 2);
        assert!(
            objects.iter().any(|(id, translation)| {
                id == "spot" && *translation == Vec3::new(1.0, 2.0, 3.0)
            })
        );

        app.world_mut().resource_mut::<DisplayedScene>().0 = SceneSnapshot {
            scene_id: "stage".to_owned(),
            sequence: 0,
            objects: vec![SceneObjectSnapshot {
                id: "stage".to_owned(),
                schema: "spatial.group@1".to_owned(),
                parent: String::new(),
                geometry: String::new(),
                position: (0.0, 0.0, 0.0),
                properties: Vec::new(),
            }],
        };
        app.update();
        let mut query = app.world_mut().query::<(&SceneObjectId, &Transform)>();
        let objects = query
            .iter(app.world())
            .map(|(id, transform)| (id.0.clone(), transform.translation))
            .collect::<Vec<_>>();
        assert_eq!(objects.len(), 1);
        assert_eq!(objects[0].0, "stage");
    }

    #[test]
    fn geometry_system_attaches_a_gltf_world_root() {
        let mut app = App::new();
        app.add_plugins(MinimalPlugins)
            .add_plugins(bevy::asset::AssetPlugin::default())
            .init_asset::<bevy::world_serialization::WorldAsset>()
            .add_systems(Update, load_geometries);
        let entity = app
            .world_mut()
            .spawn((
                SceneGeometry("models/spot.glb".to_owned()),
                SceneGeometryState::default(),
            ))
            .id();
        app.update();
        assert!(
            app.world().get::<WorldAssetRoot>(entity).is_some(),
            "expected a loaded world root component"
        );
    }

    #[test]
    fn mouse_controls_orbit_pan_and_zoom_the_camera() {
        let snapshot = SceneSnapshot {
            scene_id: "stage".to_owned(),
            sequence: 0,
            objects: vec![SceneObjectSnapshot {
                id: "spot".to_owned(),
                schema: "spatial.group@1".to_owned(),
                parent: String::new(),
                geometry: String::new(),
                position: (0.0, 0.0, 0.0),
                properties: Vec::new(),
            }],
        };
        let mut app = App::new();
        app.add_plugins(MinimalPlugins)
            .insert_resource(DisplayedScene(snapshot))
            .init_resource::<CameraRig>()
            .init_resource::<ButtonInput<KeyCode>>()
            .init_resource::<ButtonInput<MouseButton>>()
            .init_resource::<AccumulatedMouseMotion>()
            .init_resource::<AccumulatedMouseScroll>()
            .add_systems(Update, (fit_camera, camera_controls));
        let camera = app
            .world_mut()
            .spawn((Camera3d::default(), Transform::default()))
            .id();
        app.update();
        let initial = app.world().get::<Transform>(camera).unwrap().translation;
        app.world_mut()
            .resource_mut::<ButtonInput<MouseButton>>()
            .press(MouseButton::Left);
        app.world_mut()
            .resource_mut::<AccumulatedMouseMotion>()
            .delta = Vec2::new(20.0, 10.0);
        app.update();
        let orbited = app.world().get::<Transform>(camera).unwrap().translation;
        assert_ne!(initial, orbited);

        app.world_mut()
            .resource_mut::<ButtonInput<MouseButton>>()
            .release(MouseButton::Left);
        app.world_mut()
            .resource_mut::<AccumulatedMouseMotion>()
            .delta = Vec2::ZERO;
        app.world_mut()
            .resource_mut::<AccumulatedMouseScroll>()
            .delta = Vec2::new(0.0, 1.0);
        app.update();
        let zoomed = app.world().get::<Transform>(camera).unwrap().translation;
        assert_ne!(orbited, zoomed);
    }

    #[test]
    fn camera_fits_scene_bounds() {
        let snapshot = SceneSnapshot {
            scene_id: "stage".to_owned(),
            sequence: 0,
            objects: vec![
                SceneObjectSnapshot {
                    id: "a".to_owned(),
                    schema: "spatial.group@1".to_owned(),
                    parent: String::new(),
                    geometry: String::new(),
                    position: (-2.0, -2.0, 0.0),
                    properties: Vec::new(),
                },
                SceneObjectSnapshot {
                    id: "b".to_owned(),
                    schema: "spatial.group@1".to_owned(),
                    parent: String::new(),
                    geometry: String::new(),
                    position: (2.0, 2.0, 4.0),
                    properties: Vec::new(),
                },
            ],
        };
        let mut app = App::new();
        app.add_plugins(MinimalPlugins)
            .insert_resource(DisplayedScene(snapshot))
            .init_resource::<CameraRig>()
            .init_resource::<ButtonInput<KeyCode>>()
            .add_systems(Update, fit_camera);
        let camera = app
            .world_mut()
            .spawn((Camera3d::default(), Transform::default()))
            .id();
        app.update();
        let transform = app.world().get::<Transform>(camera).unwrap();
        assert!(transform.translation.length() > 4.0);
    }

    #[test]
    fn live_feed_labels_sequence_gaps_as_stale() {
        let initial = SceneSnapshot {
            scene_id: "stage".to_owned(),
            sequence: 0,
            objects: Vec::new(),
        };
        let (sender, receiver) = std::sync::mpsc::channel();
        let mut app = App::new();
        app.add_plugins(MinimalPlugins)
            .add_plugins(FugueVizPlugin::new(initial))
            .add_plugins(FugueLiveFeedPlugin::new(receiver));
        app.update();
        for sequence in [1, 3] {
            sender
                .send(SceneSnapshot {
                    scene_id: "stage".to_owned(),
                    sequence,
                    objects: Vec::new(),
                })
                .unwrap();
            app.update();
        }
        let health = *app.world().resource::<SceneFeedHealth>();
        assert_eq!(health.sequence, 3);
        assert_eq!(health.gaps, 1);
        assert!(health.stale);
        sender
            .send(SceneSnapshot {
                scene_id: "stage".to_owned(),
                sequence: 4,
                objects: Vec::new(),
            })
            .unwrap();
        app.update();
        let health = *app.world().resource::<SceneFeedHealth>();
        assert!(!health.stale);
    }

    #[test]
    fn live_feed_updates_the_displayed_scene() {
        let initial = SceneSnapshot {
            scene_id: "stage".to_owned(),
            sequence: 0,
            objects: Vec::new(),
        };
        let (sender, receiver) = std::sync::mpsc::channel();
        let mut app = App::new();
        app.add_plugins(MinimalPlugins)
            .add_plugins(FugueVizPlugin::new(initial))
            .add_plugins(FugueLiveFeedPlugin::new(receiver));
        app.update();
        sender
            .send(SceneSnapshot {
                scene_id: "stage".to_owned(),
                sequence: 1,
                objects: vec![SceneObjectSnapshot {
                    id: "spot".to_owned(),
                    schema: "lighting.moving_head@1".to_owned(),
                    parent: String::new(),
                    geometry: String::new(),
                    position: (2.0, 3.0, 0.0),
                    properties: vec![ScenePropertySnapshot {
                        name: "level".to_owned(),
                        port: "tracking.out".to_owned(),
                        value: Some(fugue_lang_core::ir::Value::F64(0.75)),
                        tag: None,
                    }],
                }],
            })
            .unwrap();
        app.update();
        let mut query = app
            .world_mut()
            .query::<(&SceneObjectId, &Transform, &SceneObjectProperties)>();
        let objects = query.iter(app.world()).collect::<Vec<_>>();
        assert_eq!(objects.len(), 1);
        assert_eq!(objects[0].0.0, "spot");
        assert_eq!(objects[0].1.translation, Vec3::new(2.0, 3.0, 0.0));
        assert_eq!(
            objects[0].2.0[0].value,
            Some(fugue_lang_core::ir::Value::F64(0.75))
        );
    }
}
