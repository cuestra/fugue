//! Read-only scene visualization.
//!
//! The first viewport is deliberately renderer-free: it emits deterministic
//! SVG/HTML from a scene snapshot. A GPU/glTF backend can replace the drawing
//! layer without giving the viewer any write path into the executor.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write;
use std::sync::{Arc, Mutex, mpsc::Receiver};

use bevy::light::PointLight;
use bevy::prelude::*;
use fugue_scene::{ScenePropertySnapshot, SceneSnapshot};

const WIDTH: f64 = 720.0;
const HEIGHT: f64 = 480.0;
const MARGIN: f64 = 48.0;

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
        let _ = writeln!(
            svg,
            r##"<text x="{:.2}" y="{:.2}" fill="#e8eef5" font-family="sans-serif" font-size="12">{} <tspan fill="#91a4b7">{}</tspan></text>"##,
            x + 12.0,
            y - 10.0,
            escape(&object.id),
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
    )>,
) {
    let mut entities = objects
        .iter()
        .map(|(entity, id, _, _, _)| (id.0.clone(), entity))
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
            if let Ok((_, _, mut transform, mut properties, mut geometry)) = objects.get_mut(entity)
            {
                transform.translation = translation;
                properties.0 = object.properties.clone();
                geometry.0 = object.geometry.clone();
            }
        } else {
            let entity = commands
                .spawn((
                    SceneObjectId(object.id.clone()),
                    Transform::from_translation(translation),
                    SceneObjectProperties(object.properties.clone()),
                    SceneGeometry(object.geometry.clone()),
                ))
                .id();
            entities.insert(object.id.clone(), entity);
        }
    }
    for (entity, id, _, _, _) in objects.iter() {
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

fn apply_scene_feed(feed: Res<SceneFeed>, mut scene: ResMut<DisplayedScene>) {
    let Ok(receiver) = feed.0.lock() else {
        return;
    };
    while let Ok(snapshot) = receiver.try_recv() {
        scene.0 = snapshot;
    }
}

/// Renderer systems used by the interactive viewer.
struct FugueRenderPlugin;

impl Plugin for FugueRenderPlugin {
    fn build(&self, app: &mut App) {
        app.add_systems(Startup, setup_camera)
            .add_systems(Update, (draw_scene, load_geometries));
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

fn draw_scene(
    mut gizmos: Gizmos,
    objects: Query<(&Transform, Option<&SceneObjectProperties>), With<SceneObjectId>>,
) {
    for (transform, properties) in &objects {
        let position = transform.translation.truncate() * 40.0;
        let intensity = properties
            .and_then(|properties| {
                properties
                    .0
                    .iter()
                    .find_map(|property| match property.value {
                        Some(fugue_ir::Value::F64(value)) => Some(value.clamp(0.0, 1.0)),
                        _ => None,
                    })
            })
            .unwrap_or(0.5);
        let color = Color::srgb(
            0.32 + intensity as f32 * 0.5,
            0.78 - intensity as f32 * 0.2,
            0.72,
        );
        gizmos.circle_2d(position, 8.0 + intensity as f32 * 8.0, color);
    }
}

fn load_geometries(
    mut commands: Commands,
    asset_server: Res<AssetServer>,
    objects: Query<(Entity, &SceneGeometry), Without<GeometryLoaded>>,
) {
    for (entity, geometry) in &objects {
        if geometry.0.is_empty() {
            commands.entity(entity).insert(GeometryLoaded);
            continue;
        }
        let handle = asset_server.load(format!("{}#Scene0", geometry.0));
        commands
            .entity(entity)
            .insert((WorldAssetRoot(handle), GeometryLoaded));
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
    use fugue_scene::SceneObjectSnapshot;

    #[test]
    fn svg_contains_objects_and_labels() {
        let snapshot = SceneSnapshot {
            scene_id: "stage".to_owned(),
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
    fn bevy_plugin_spawns_updates_and_removes_objects() {
        let snapshot = SceneSnapshot {
            scene_id: "stage".to_owned(),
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
            .spawn(SceneGeometry("models/spot.glb".to_owned()))
            .id();
        app.update();
        assert!(
            app.world().get::<WorldAssetRoot>(entity).is_some(),
            "expected a loaded world root component"
        );
    }

    #[test]
    fn live_feed_updates_the_displayed_scene() {
        let initial = SceneSnapshot {
            scene_id: "stage".to_owned(),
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
                objects: vec![SceneObjectSnapshot {
                    id: "spot".to_owned(),
                    schema: "lighting.moving_head@1".to_owned(),
                    parent: String::new(),
                    geometry: String::new(),
                    position: (2.0, 3.0, 0.0),
                    properties: vec![ScenePropertySnapshot {
                        name: "level".to_owned(),
                        port: "tracking.out".to_owned(),
                        value: Some(fugue_ir::Value::F64(0.75)),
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
        assert_eq!(objects[0].2.0[0].value, Some(fugue_ir::Value::F64(0.75)));
    }
}
