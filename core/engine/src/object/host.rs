//! Host-defined exotic objects.
//!
//! A [`HostObject`] is an object whose essential internal methods are
//! implemented by the embedder through a [`HostObjectHandler`]. This is the
//! hook an embedder needs for objects such as a browser's `WindowProxy` or
//! the DOM's legacy platform objects (`HTMLCollection`, `Storage`, ...), whose
//! properties are computed rather than stored.
//!
//! Unlike a `Proxy`, a host object has no target and no invariant checks: the
//! embedder is responsible for keeping its answers consistent, as the
//! specification requires of host-defined exotic objects. Every handler method
//! defaults to the ordinary object behavior on the object's own property
//! storage, so a handler overrides only what it computes.

use std::rc::Rc;

use boa_gc::{Finalize, Trace};

use crate::{
    Context, JsData, JsObject, JsResult, JsValue,
    object::{
        JsPrototype,
        internal_methods::{
            InternalMethodPropertyContext, InternalObjectMethods, ORDINARY_INTERNAL_METHODS,
            ordinary_define_own_property, ordinary_delete, ordinary_get, ordinary_get_own_property,
            ordinary_get_prototype_of, ordinary_has_property, ordinary_is_extensible,
            ordinary_own_property_keys, ordinary_prevent_extensions, ordinary_set,
            ordinary_set_prototype_of,
        },
        shape::slot::SlotAttributes,
    },
    property::{PropertyDescriptor, PropertyKey},
};

/// The essential internal methods of a [`HostObject`].
///
/// Each method receives the host object itself. The defaults are the ordinary
/// object algorithms, operating on the object's own property storage.
pub trait HostObjectHandler: 'static {
    /// `[[GetPrototypeOf]] ( )`
    fn get_prototype_of(&self, obj: &JsObject, context: &mut Context) -> JsResult<JsPrototype> {
        ordinary_get_prototype_of(obj, context)
    }

    /// `[[SetPrototypeOf]] ( V )`
    fn set_prototype_of(
        &self,
        obj: &JsObject,
        proto: JsPrototype,
        context: &mut Context,
    ) -> JsResult<bool> {
        ordinary_set_prototype_of(obj, proto, context)
    }

    /// `[[IsExtensible]] ( )`
    fn is_extensible(&self, obj: &JsObject, context: &mut Context) -> JsResult<bool> {
        ordinary_is_extensible(obj, context)
    }

    /// `[[PreventExtensions]] ( )`
    fn prevent_extensions(&self, obj: &JsObject, context: &mut Context) -> JsResult<bool> {
        ordinary_prevent_extensions(obj, context)
    }

    /// `[[GetOwnProperty]] ( P )`
    fn get_own_property(
        &self,
        obj: &JsObject,
        key: &PropertyKey,
        context: &mut Context,
    ) -> JsResult<Option<PropertyDescriptor>> {
        let context = &mut InternalMethodPropertyContext::new(context);
        Ok(ordinary_get_own_property(obj, key, context)?.map(PropertyDescriptor::from))
    }

    /// `[[DefineOwnProperty]] ( P, Desc )`
    fn define_own_property(
        &self,
        obj: &JsObject,
        key: &PropertyKey,
        desc: PropertyDescriptor,
        context: &mut Context,
    ) -> JsResult<bool> {
        ordinary_define_own_property(
            obj,
            key,
            desc,
            &mut InternalMethodPropertyContext::new(context),
        )
    }

    /// `[[HasProperty]] ( P )`
    fn has_property(
        &self,
        obj: &JsObject,
        key: &PropertyKey,
        context: &mut Context,
    ) -> JsResult<bool> {
        ordinary_has_property(obj, key, &mut InternalMethodPropertyContext::new(context))
    }

    /// `[[Get]] ( P, Receiver )`
    fn get(
        &self,
        obj: &JsObject,
        key: &PropertyKey,
        receiver: JsValue,
        context: &mut Context,
    ) -> JsResult<JsValue> {
        ordinary_get(
            obj,
            key,
            receiver,
            &mut InternalMethodPropertyContext::new(context),
        )
    }

    /// `[[Set]] ( P, V, Receiver )`
    fn set(
        &self,
        obj: &JsObject,
        key: PropertyKey,
        value: JsValue,
        receiver: JsValue,
        context: &mut Context,
    ) -> JsResult<bool> {
        ordinary_set(
            obj,
            key,
            value,
            receiver,
            &mut InternalMethodPropertyContext::new(context),
        )
    }

    /// `[[Delete]] ( P )`
    fn delete(&self, obj: &JsObject, key: &PropertyKey, context: &mut Context) -> JsResult<bool> {
        ordinary_delete(obj, key, &mut InternalMethodPropertyContext::new(context))
    }

    /// `[[OwnPropertyKeys]] ( )`
    fn own_property_keys(
        &self,
        obj: &JsObject,
        context: &mut Context,
    ) -> JsResult<Vec<PropertyKey>> {
        ordinary_own_property_keys(obj, context)
    }
}

/// The ordinary object algorithms on a host object's own storage, for a
/// handler that overrides a method and still needs its default behavior.
pub mod ordinary {
    use super::{
        Context, InternalMethodPropertyContext, JsObject, JsResult, JsValue, PropertyDescriptor,
        PropertyKey,
    };

    /// `OrdinaryGetOwnProperty ( O, P )`
    pub fn get_own_property(
        obj: &JsObject,
        key: &PropertyKey,
        context: &mut Context,
    ) -> JsResult<Option<PropertyDescriptor>> {
        let context = &mut InternalMethodPropertyContext::new(context);
        Ok(super::ordinary_get_own_property(obj, key, context)?.map(PropertyDescriptor::from))
    }

    /// `OrdinaryDefineOwnProperty ( O, P, Desc )`
    pub fn define_own_property(
        obj: &JsObject,
        key: &PropertyKey,
        desc: PropertyDescriptor,
        context: &mut Context,
    ) -> JsResult<bool> {
        let context = &mut InternalMethodPropertyContext::new(context);
        super::ordinary_define_own_property(obj, key, desc, context)
    }

    /// `OrdinaryGet ( O, P, Receiver )`
    pub fn get(
        obj: &JsObject,
        key: &PropertyKey,
        receiver: JsValue,
        context: &mut Context,
    ) -> JsResult<JsValue> {
        super::ordinary_get(
            obj,
            key,
            receiver,
            &mut InternalMethodPropertyContext::new(context),
        )
    }

    /// `OrdinaryOwnPropertyKeys ( O )`
    pub fn own_property_keys(obj: &JsObject, context: &mut Context) -> JsResult<Vec<PropertyKey>> {
        super::ordinary_own_property_keys(obj, context)
    }
}

/// The data of a host-defined exotic object; see the [module docs](self).
#[derive(Trace, Finalize)]
pub struct HostObject {
    #[unsafe_ignore_trace]
    handler: Rc<dyn HostObjectHandler>,
}

impl std::fmt::Debug for HostObject {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("HostObject").finish_non_exhaustive()
    }
}

impl HostObject {
    /// Creates a host object with the given prototype, whose internal methods
    /// are `handler`'s.
    ///
    /// The handler must not hold garbage-collected values: it is not traced.
    /// Keep such values in the object's own properties or in embedder storage
    /// that is traced some other way.
    pub fn create(prototype: Option<JsObject>, handler: Rc<dyn HostObjectHandler>) -> JsObject {
        JsObject::from_proto_and_data(prototype, Self { handler }).upcast()
    }

    /// The handler of `obj`, if it is a host object.
    #[must_use]
    pub fn handler(obj: &JsObject) -> Option<Rc<dyn HostObjectHandler>> {
        obj.downcast_ref::<Self>().map(|h| h.handler.clone())
    }
}

impl JsData for HostObject {
    fn internal_methods(&self) -> &'static InternalObjectMethods {
        static METHODS: InternalObjectMethods = InternalObjectMethods {
            __get_prototype_of__: host_get_prototype_of,
            __set_prototype_of__: host_set_prototype_of,
            __is_extensible__: host_is_extensible,
            __prevent_extensions__: host_prevent_extensions,
            __get_own_property__: host_get_own_property,
            __define_own_property__: host_define_own_property,
            __has_property__: host_has_property,
            __try_get__: host_try_get,
            __get__: host_get,
            __set__: host_set,
            __delete__: host_delete,
            __own_property_keys__: host_own_property_keys,
            ..ORDINARY_INTERNAL_METHODS
        };
        &METHODS
    }
}

/// The essential internal methods themselves, as `Reflect` exposes them to
/// scripts: what an embedder needs to forward a host object's operations to
/// another object.
impl JsObject {
    /// `[[GetOwnProperty]] ( P )`
    pub fn get_own_property_descriptor(
        &self,
        key: &PropertyKey,
        context: &mut Context,
    ) -> JsResult<Option<PropertyDescriptor>> {
        let context = &mut InternalMethodPropertyContext::new(context);
        Ok(self
            .__get_own_property__(key, context)?
            .map(PropertyDescriptor::from))
    }

    /// `[[DefineOwnProperty]] ( P, Desc )`, reporting failure as `false`.
    pub fn define_own_property(
        &self,
        key: &PropertyKey,
        desc: PropertyDescriptor,
        context: &mut Context,
    ) -> JsResult<bool> {
        self.__define_own_property__(key, desc, &mut InternalMethodPropertyContext::new(context))
    }

    /// `[[Get]] ( P, Receiver )`
    pub fn get_with_receiver(
        &self,
        key: &PropertyKey,
        receiver: JsValue,
        context: &mut Context,
    ) -> JsResult<JsValue> {
        self.__get__(
            key,
            receiver,
            &mut InternalMethodPropertyContext::new(context),
        )
    }

    /// `[[Set]] ( P, V, Receiver )`, reporting failure as `false`.
    pub fn set_with_receiver(
        &self,
        key: PropertyKey,
        value: JsValue,
        receiver: JsValue,
        context: &mut Context,
    ) -> JsResult<bool> {
        self.__set__(
            key,
            value,
            receiver,
            &mut InternalMethodPropertyContext::new(context),
        )
    }

    /// `[[Delete]] ( P )`, reporting failure as `false`.
    pub fn delete_property(&self, key: &PropertyKey, context: &mut Context) -> JsResult<bool> {
        self.__delete__(key, &mut InternalMethodPropertyContext::new(context))
    }

    /// `[[GetPrototypeOf]] ( )`
    pub fn get_prototype_of(&self, context: &mut Context) -> JsResult<JsPrototype> {
        self.__get_prototype_of__(context)
    }

    /// `[[SetPrototypeOf]] ( V )`, reporting failure as `false`.
    pub fn set_prototype_of(&self, proto: JsPrototype, context: &mut Context) -> JsResult<bool> {
        self.__set_prototype_of__(proto, context)
    }

    /// `[[PreventExtensions]] ( )`, reporting failure as `false`.
    pub fn prevent_extensions(&self, context: &mut Context) -> JsResult<bool> {
        self.__prevent_extensions__(context)
    }
}

fn handler(obj: &JsObject) -> Rc<dyn HostObjectHandler> {
    HostObject::handler(obj).expect("host object internal method on a non-host object")
}

fn uncacheable(context: &mut InternalMethodPropertyContext<'_>) {
    context.slot().attributes |= SlotAttributes::NOT_CACHEABLE;
}

fn host_get_prototype_of(obj: &JsObject, context: &mut Context) -> JsResult<JsPrototype> {
    handler(obj).get_prototype_of(obj, context)
}

fn host_set_prototype_of(
    obj: &JsObject,
    proto: JsPrototype,
    context: &mut Context,
) -> JsResult<bool> {
    handler(obj).set_prototype_of(obj, proto, context)
}

fn host_is_extensible(obj: &JsObject, context: &mut Context) -> JsResult<bool> {
    handler(obj).is_extensible(obj, context)
}

fn host_prevent_extensions(obj: &JsObject, context: &mut Context) -> JsResult<bool> {
    handler(obj).prevent_extensions(obj, context)
}

fn host_get_own_property(
    obj: &JsObject,
    key: &PropertyKey,
    context: &mut InternalMethodPropertyContext<'_>,
) -> JsResult<Option<crate::property::CompletePropertyDescriptor>> {
    uncacheable(context);
    Ok(handler(obj)
        .get_own_property(obj, key, context)?
        .map(PropertyDescriptor::complete_property_descriptor))
}

fn host_define_own_property(
    obj: &JsObject,
    key: &PropertyKey,
    desc: PropertyDescriptor,
    context: &mut InternalMethodPropertyContext<'_>,
) -> JsResult<bool> {
    uncacheable(context);
    handler(obj).define_own_property(obj, key, desc, context)
}

fn host_has_property(
    obj: &JsObject,
    key: &PropertyKey,
    context: &mut InternalMethodPropertyContext<'_>,
) -> JsResult<bool> {
    uncacheable(context);
    handler(obj).has_property(obj, key, context)
}

fn host_try_get(
    obj: &JsObject,
    key: &PropertyKey,
    receiver: JsValue,
    context: &mut InternalMethodPropertyContext<'_>,
) -> JsResult<Option<JsValue>> {
    uncacheable(context);
    let h = handler(obj);
    if h.has_property(obj, key, context)? {
        Ok(Some(h.get(obj, key, receiver, context)?))
    } else {
        Ok(None)
    }
}

fn host_get(
    obj: &JsObject,
    key: &PropertyKey,
    receiver: JsValue,
    context: &mut InternalMethodPropertyContext<'_>,
) -> JsResult<JsValue> {
    uncacheable(context);
    handler(obj).get(obj, key, receiver, context)
}

fn host_set(
    obj: &JsObject,
    key: PropertyKey,
    value: JsValue,
    receiver: JsValue,
    context: &mut InternalMethodPropertyContext<'_>,
) -> JsResult<bool> {
    uncacheable(context);
    handler(obj).set(obj, key, value, receiver, context)
}

fn host_delete(
    obj: &JsObject,
    key: &PropertyKey,
    context: &mut InternalMethodPropertyContext<'_>,
) -> JsResult<bool> {
    uncacheable(context);
    handler(obj).delete(obj, key, context)
}

fn host_own_property_keys(obj: &JsObject, context: &mut Context) -> JsResult<Vec<PropertyKey>> {
    handler(obj).own_property_keys(obj, context)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Source, js_string};

    /// Every string-keyed property reads as its key's length until written.
    struct Lengths;

    impl HostObjectHandler for Lengths {
        fn get_own_property(
            &self,
            obj: &JsObject,
            key: &PropertyKey,
            context: &mut Context,
        ) -> JsResult<Option<PropertyDescriptor>> {
            let context = &mut InternalMethodPropertyContext::new(context);
            if let Some(d) = ordinary_get_own_property(obj, key, context)? {
                return Ok(Some(d.into()));
            }
            let PropertyKey::String(s) = key else {
                return Ok(None);
            };
            Ok(Some(
                PropertyDescriptor::builder()
                    .value(s.len())
                    .writable(true)
                    .enumerable(true)
                    .configurable(true)
                    .build(),
            ))
        }

        fn get(
            &self,
            obj: &JsObject,
            key: &PropertyKey,
            receiver: JsValue,
            context: &mut Context,
        ) -> JsResult<JsValue> {
            match self.get_own_property(obj, key, context)? {
                Some(d) if d.is_data_descriptor() => Ok(d.expect_value().clone()),
                _ => ordinary_get(
                    obj,
                    key,
                    receiver,
                    &mut InternalMethodPropertyContext::new(context),
                ),
            }
        }
    }

    #[test]
    fn host_object_computes_properties() {
        let context = &mut Context::default();
        let proto = context.intrinsics().constructors().object().prototype();
        let o = HostObject::create(Some(proto), Rc::new(Lengths));
        context
            .register_global_property(js_string!("h"), o, crate::property::Attribute::all())
            .unwrap();
        let v = context
            .eval(Source::from_bytes(
                "h.x = 7; [h.abc, 'hello' in h, h.x, Object.getOwnPropertyDescriptor(h, 'ab').value].join()",
            ))
            .unwrap();
        assert_eq!(v.to_string(context).unwrap(), js_string!("3,true,7,2"));
    }
}
