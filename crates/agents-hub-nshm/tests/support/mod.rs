//! Shared Native Shell test host for public session boundary tests.

use agents_hub_nshm::FrameView;
use nsh_core::element::{Arg, Callback, JsIn, JsRaw};

struct NoopCallback;

impl nsh_core::element::CallbackHandle for NoopCallback {
    fn call_now(&self, _call: nsh_core::element::JsCall) {}
    fn post(&self, _call: nsh_core::element::JsCall) {}
}

pub struct JsonTestHost {
    values: std::cell::RefCell<Vec<serde_json::Value>>,
}

impl JsonTestHost {
    pub fn new() -> Self {
        Self {
            values: std::cell::RefCell::new(Vec::new()),
        }
    }

    fn put(&self, value: serde_json::Value) -> JsRaw {
        let mut values = self.values.borrow_mut();
        values.push(value);
        JsRaw([(values.len() - 1) as u64, 0])
    }

    fn get(&self, raw: JsRaw) -> serde_json::Value {
        self.values.borrow()[raw.0[0] as usize].clone()
    }
}

impl Default for JsonTestHost {
    fn default() -> Self {
        Self::new()
    }
}

impl nsh_core::element::JsHost for JsonTestHost {
    fn kind(&self, _v: JsRaw) -> nsh_core::element::JsKind {
        unimplemented!()
    }
    fn bool(&self, _v: JsRaw) -> Option<bool> {
        unimplemented!()
    }
    fn number(&self, _v: JsRaw) -> Option<f64> {
        unimplemented!()
    }
    fn string(&self, _v: JsRaw) -> Option<String> {
        unimplemented!()
    }
    fn bytes(&self, _v: JsRaw) -> Option<Vec<u8>> {
        unimplemented!()
    }
    fn len(&self, _v: JsRaw) -> Result<Option<usize>, nsh_core::element::PropError> {
        unimplemented!()
    }
    fn index(&self, _v: JsRaw, _i: usize) -> Result<JsRaw, nsh_core::element::PropError> {
        unimplemented!()
    }
    fn field(&self, _v: JsRaw, _key: &str) -> Result<JsRaw, nsh_core::element::PropError> {
        unimplemented!()
    }
    fn keys(&self, _v: JsRaw) -> Result<Vec<String>, nsh_core::element::PropError> {
        unimplemented!()
    }
    fn date(&self, _v: JsRaw) -> Option<f64> {
        unimplemented!()
    }
    fn to_json(&self, v: JsRaw) -> Result<nsh_core::JsonValue, nsh_core::element::PropError> {
        Ok(self.get(v))
    }
    fn describe(&self, _v: JsRaw) -> String {
        unimplemented!()
    }
    fn style(&self, _v: JsRaw) -> Result<nsh_core::StylePatch, nsh_core::element::PropError> {
        unimplemented!()
    }
    fn node(&self, _v: JsRaw) -> Option<nsh_core::NodeId> {
        unimplemented!()
    }
    fn node_value(&self, _id: nsh_core::NodeId) -> JsRaw {
        unimplemented!()
    }
    fn instance(&self, _v: JsRaw) -> Option<std::rc::Rc<dyn nsh_core::element::ClassInstance>> {
        unimplemented!()
    }
    fn callback(&self, _v: JsRaw) -> Option<std::rc::Rc<dyn nsh_core::element::CallbackHandle>> {
        Some(std::rc::Rc::new(NoopCallback))
    }
    fn free(&self, _v: JsRaw) {}
    fn undefined(&self) -> JsRaw {
        self.put(serde_json::Value::Null)
    }
    fn null(&self) -> JsRaw {
        self.put(serde_json::Value::Null)
    }
    fn new_bool(&self, b: bool) -> JsRaw {
        self.put(serde_json::Value::Bool(b))
    }
    fn new_number(&self, n: f64) -> JsRaw {
        self.put(serde_json::json!(n))
    }
    fn new_string(&self, s: &str) -> Result<JsRaw, nsh_core::element::PropError> {
        Ok(self.put(serde_json::Value::String(s.to_owned())))
    }
    fn new_bytes(&self, _bytes: &[u8]) -> Result<JsRaw, nsh_core::element::PropError> {
        unimplemented!()
    }
    fn new_date(&self, _millis: f64) -> Result<JsRaw, nsh_core::element::PropError> {
        unimplemented!()
    }
    fn new_array(&self, items: Vec<JsRaw>) -> Result<JsRaw, nsh_core::element::PropError> {
        let values: Vec<serde_json::Value> = items.into_iter().map(|item| self.get(item)).collect();
        Ok(self.put(serde_json::Value::Array(values)))
    }
    fn new_object(&self) -> Result<JsRaw, nsh_core::element::PropError> {
        Ok(self.put(serde_json::Value::Object(serde_json::Map::new())))
    }
    fn set_field(
        &self,
        obj: JsRaw,
        key: &str,
        value: JsRaw,
    ) -> Result<(), nsh_core::element::PropError> {
        let mut values = self.values.borrow_mut();
        let field = values
            .get(value.0[0] as usize)
            .cloned()
            .expect("field value");
        let target = values.get_mut(obj.0[0] as usize).expect("object slot");
        let Some(map) = target.as_object_mut() else {
            panic!("set_field on a non-object");
        };
        map.insert(key.to_owned(), field);
        Ok(())
    }
    fn json(&self, v: &nsh_core::JsonValue) -> Result<JsRaw, nsh_core::element::PropError> {
        Ok(self.put(v.clone()))
    }
    fn wrap(
        &self,
        _instance: std::rc::Rc<dyn nsh_core::element::ClassInstance>,
    ) -> Result<JsRaw, nsh_core::element::PropError> {
        unimplemented!()
    }
    fn arg(&self, _i: usize) -> JsRaw {
        unimplemented!()
    }
    fn this(&self) -> JsRaw {
        unimplemented!()
    }
    fn construct(
        &self,
        _instance: std::rc::Rc<dyn nsh_core::element::ClassInstance>,
    ) -> Result<JsRaw, nsh_core::element::PropError> {
        unimplemented!()
    }
}

pub fn noop_frame_callback(host: &JsonTestHost) -> Callback<FrameView, ()> {
    let input = JsIn::new(host, JsRaw([0, 0]));
    <Callback<FrameView, ()> as Arg>::from_js(input).expect("frame callback")
}
