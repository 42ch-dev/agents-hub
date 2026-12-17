use std::fmt;

use nsh_core::element::{JsHost, JsIn, JsOwned, JsValue, PropError, TsTypes};

pub struct PolicyCallback<A, R>(nsh_core::element::Callback<A, R>);

impl<A, R> Clone for PolicyCallback<A, R> {
    fn clone(&self) -> Self {
        Self(self.0.clone())
    }
}

impl<A, R> fmt::Debug for PolicyCallback<A, R> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("PolicyCallback")
    }
}

impl<A: nsh_core::element::CallbackArgs + 'static, R: nsh_core::element::CallbackRet + 'static>
    JsValue for PolicyCallback<A, R>
{
    fn ts_type(types: &mut TsTypes) -> String {
        <nsh_core::element::Callback<A, R> as nsh_core::element::Arg>::ts_type(types)
    }
    fn from_js(value: JsIn<'_>) -> Result<Self, PropError> {
        <nsh_core::element::Callback<A, R> as nsh_core::element::Arg>::from_js(value).map(Self)
    }
    fn to_js<'a>(&self, _host: &'a dyn JsHost) -> Result<JsOwned<'a>, PropError> {
        Err(PropError("permission callbacks are input-only".to_owned()))
    }
}

impl<A, R> PolicyCallback<A, R> {
    #[cfg(feature = "fixture")]
    pub(crate) fn into_callback(self) -> nsh_core::element::Callback<A, R> {
        self.0
    }
}
