//! Typed host boundary for the venue source package.
use super::*;
use fugue_compiler::{
    PackageRegistry,
    pure::{EvalLimits, FunctionEnv, PureValue as V},
};

trait Encode {
    fn encode(&self) -> V;
}
impl Encode for String {
    fn encode(&self) -> V {
        V::String(self.clone())
    }
}
impl Encode for f64 {
    fn encode(&self) -> V {
        V::F64(*self)
    }
}
impl Encode for u16 {
    fn encode(&self) -> V {
        V::F64(f64::from(*self))
    }
}
impl Encode for AssetRef {
    fn encode(&self) -> V {
        V::Asset(self.clone())
    }
}
impl<T: Encode> Encode for Vec<T> {
    fn encode(&self) -> V {
        V::List(self.iter().map(Encode::encode).collect())
    }
}
macro_rules! record{
 ($ty:ty,$($field:ident),+) => {
 impl Encode for $ty{fn encode(&self)->V{V::Record(BTreeMap::from([$((stringify!($field).to_owned(), self.$field.encode())),+]))}}
 }
}
record!(Limits, min_pan, max_pan, min_tilt, max_tilt);
record!(Node, id, capabilities);
record!(
    Device,
    id,
    kind,
    endpoint,
    profile,
    mode,
    universe,
    address,
    limits,
    capabilities
);
record!(Route, from, to, protocol);
record!(Venue, id, version, nodes, devices, routes);
record!(Role, id, kind, requirements);
record!(Production, id, version, roles);

fn failure(message: impl Into<String>) -> VenueDiagnostic {
    error("E_VENUE_POLICY", message)
}
fn text<'a>(value: &'a V, key: &str) -> Result<&'a str, VenueDiagnostic> {
    match value.as_record().and_then(|r| r.get(key)) {
        Some(V::String(s)) => Ok(s),
        _ => Err(failure(format!("invalid field {key}"))),
    }
}
fn diagnostics(value: &V) -> Result<Vec<VenueDiagnostic>, VenueDiagnostic> {
    value
        .as_list()
        .ok_or_else(|| failure("expected diagnostics"))?
        .iter()
        .map(|v| {
            let name = text(v, "code")?;
            let code = CODES
                .iter()
                .copied()
                .find(|c| *c == name)
                .ok_or_else(|| failure(format!("unknown venue diagnostic {name}")))?;
            Ok(error(code, text(v, "message")?))
        })
        .collect()
}

pub struct VenuePolicy {
    env: FunctionEnv,
    limits: EvalLimits,
}
fn inventory(v: &Venue) -> Result<V, VenueDiagnostic> {
    // Reject bad asset kinds before crossing the typed Asset<Gdtf> boundary.
    if let Some(device) = v.devices.iter().find(|d| d.profile.kind != "Gdtf") {
        return Err(error(
            "E_VENUE_PROFILE",
            format!(
                "venue device `{}` profile has kind `{}`, expected `Gdtf`",
                device.id, device.profile.kind
            ),
        ));
    }
    Ok(v.encode())
}
impl VenuePolicy {
    pub fn load() -> Result<Self, VenueDiagnostic> {
        let mut registry = PackageRegistry::stdlib();
        registry
            .register_source_package(
                "venue",
                concat!(
                    include_str!("../../../lib/fugue/venue/inventory.fugue"),
                    "\n",
                    include_str!("../../../lib/fugue/venue/binding.fugue"),
                    "\n",
                    include_str!("../../../lib/fugue/venue/validation.fugue")
                ),
            )
            .map_err(|e| failure(format!("{e:?}")))?;
        let mut env = FunctionEnv::new(&registry);
        if let Some(e) = env.check_package("venue").first() {
            return Err(failure(e.to_string()));
        }
        Ok(Self {
            env,
            limits: EvalLimits::default(),
        })
    }
    fn call(&mut self, name: &str, args: Vec<V>) -> Result<V, VenueDiagnostic> {
        self.env
            .call("venue", name, args, &self.limits)
            .map_err(|e| failure(e.to_string()))
    }
    pub fn validate_inventory(
        &mut self,
        v: &Venue,
        p: &Production,
    ) -> Result<Vec<VenueDiagnostic>, VenueDiagnostic> {
        diagnostics(&self.call("validate_inventory", vec![inventory(v)?, p.encode()])?)
    }
}
const CODES: &[&str] = &[
    "E_VENUE_BINDING",
    "E_VENUE_CAPABILITY",
    "E_VENUE_DEVICE",
    "E_VENUE_DUPLICATE_ID",
    "E_VENUE_DUPLICATE_RESOURCE",
    "E_VENUE_LIMITS",
    "E_VENUE_NODE",
    "E_VENUE_OBSERVED_MISMATCH",
    "E_VENUE_OBSERVED_MISSING",
    "E_VENUE_OBSERVED_UNEXPECTED",
    "E_VENUE_OBSERVED_VENUE",
    "E_VENUE_PROFILE",
    "E_VENUE_RELEASE",
    "E_VENUE_REVISION",
    "E_VENUE_ROLE",
    "E_VENUE_ROUTE",
    "E_VENUE_UNBOUND",
];
