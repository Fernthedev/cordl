//! The glue's functions for release builds, tuned for speed.
//!
//! The cached fast path is `#[inline]`, so each generated method reduces
//! to a load and a call. The first lookup is `#[cold]` and out of line.
//! `dev.rs` must keep the same API.

use std::any::TypeId;

use quest_hook::libil2cpp::{
    Arguments, Gc, Generics, Il2CppClass, MethodInfo, RefType, Result, Returned, ThisArgument,
    Type,
};

use super::{
    FindMethod, M, MethodCache, generic_method_failed, no_constructor, no_generic_method,
    no_method, no_slot,
};

// Checks the `OnceLock` first; only the first call goes to `init`.
impl MethodCache for M {
    #[inline]
    fn lookup(
        &'static self,
        _key: TypeId,
        find: FindMethod,
        is_static: bool,
        name: &'static str,
    ) -> &'static MethodInfo {
        match self.0.get() {
            Some(method) => method,
            None => self.init(find, is_static, name),
        }
    }
}

impl M {
    /// Finds and stores the method. Split from `lookup` so that the fast
    /// path stays small.
    #[cold]
    #[inline(never)]
    fn init(&'static self, find: FindMethod, is_static: bool, name: &'static str) -> &'static MethodInfo {
        self.0.get_or_init(|| find(is_static, name))
    }
}

/// Calls a method found by name and signature on `T`, caching the lookup.
/// `G` holds the method's own generic arguments, `()` when it has none.
///
/// This skips the runtime signature check: the signature it looks the
/// method up by is the one it calls it with.
#[inline]
pub fn call<T, G, S, A, R, const N: usize>(
    cache: &'static impl MethodCache,
    is_static: bool,
    name: &'static str,
    this: S,
    args: A,
) -> Result<R>
where
    T: Type,
    G: Generics + 'static,
    S: ThisArgument,
    A: Arguments<N>,
    R: Returned,
{
    // The key and the finder are the only generic parts: everything after
    // this is shared by all methods.
    let method = cache.lookup(TypeId::of::<(T, G)>(), find::<T, G, A, R, N>, is_static, name);
    unsafe { method.invoke_unchecked(this, args) }
}

/// Calls the override of a virtual or interface method that the runtime
/// class of `this` uses, by its vtable slot. The override can differ for
/// each subclass, so this is never cached.
#[inline]
pub fn call_virtual<T, G, A, R, const N: usize>(
    slot: u16,
    name: &'static str,
    this: &mut T,
    args: A,
) -> Result<R>
where
    T: RefType,
    G: Generics + 'static,
    A: Arguments<N>,
    R: Returned,
{
    let class = RefType::as_object(&*this).class();
    let method = by_slot::<G>(class, T::class(), slot, name);
    unsafe { method.invoke_unchecked(this, args) }
}

/// [`call_virtual`] for a value type. A value receiver has no object
/// header and no subclass, so its own class is the runtime class.
#[inline]
pub fn call_virtual_value<T, G, S, A, R, const N: usize>(
    slot: u16,
    name: &'static str,
    this: S,
    args: A,
) -> Result<R>
where
    T: Type,
    G: Generics + 'static,
    S: ThisArgument,
    A: Arguments<N>,
    R: Returned,
{
    let method = by_slot::<G>(T::class(), T::class(), slot, name);
    unsafe { method.invoke_unchecked(this, args) }
}

/// Allocates a `T` and runs the constructor that takes `args`.
#[inline]
pub fn construct<T, G, A, const N: usize>(cache: &'static impl MethodCache, args: A) -> Result<Gc<T>>
where
    T: for<'a> Type<Held<'a> = Option<&'a mut T>>,
    G: Generics + 'static,
    A: Arguments<N>,
{
    // Allocate the object first, then run the constructor on it, as C# does.
    let object: &mut T = T::class().instantiate();
    let ctor = cache.lookup(TypeId::of::<(T, G)>(), find_constructor::<T, G, A, N>, false, ".ctor");
    let _: () = unsafe { ctor.invoke_unchecked(&mut *object, args)? };
    Ok(object.into())
}

/// The [`FindMethod`] for a method of `T` taking `A` and returning `R`.
/// `N` is the number of arguments.
#[cold]
#[inline(never)]
fn find<T, G, A, R, const N: usize>(is_static: bool, name: &'static str) -> &'static MethodInfo
where
    T: Type,
    G: Generics + 'static,
    A: Arguments<N>,
    R: Returned,
{
    let class = T::class();
    let found = match is_static {
        true => class.find_static_method::<A, G, R, N>(name),
        false => class.find_method::<A, G, R, N>(name),
    };
    let method = found.unwrap_or_else(|e| no_method(class, name, N, &e));
    instantiate::<G>(method, name)
}

/// Finds a constructor. Unlike a method, it is not instantiated with `G`.
#[cold]
#[inline(never)]
fn find_constructor<T, G, A, const N: usize>(_: bool, name: &'static str) -> &'static MethodInfo
where
    T: Type,
    G: Generics + 'static,
    A: Arguments<N>,
{
    T::class()
        .find_method::<A, G, (), N>(name)
        .unwrap_or_else(|e| no_constructor(T::class(), &e))
}

/// The method in `class`'s vtable at `slot` of `declaring`, instantiated
/// with `G`.
#[inline]
fn by_slot<G: Generics + 'static>(
    class: &'static Il2CppClass,
    declaring: &'static Il2CppClass,
    slot: u16,
    name: &'static str,
) -> &'static MethodInfo {
    let method = class
        .find_method_by_vtable(declaring, slot)
        .unwrap_or_else(|| no_slot(slot, name));
    instantiate::<G>(method, name)
}

/// Fills in a generic method's arguments. Does nothing when it has none.
#[inline]
fn instantiate<G: Generics + 'static>(
    method: &'static MethodInfo,
    name: &'static str,
) -> &'static MethodInfo {
    if G::COUNT == 0 {
        return method;
    }
    match method.make_generic::<G>() {
        Ok(Some(method)) => method,
        Ok(None) => no_generic_method(name),
        Err(e) => generic_method_failed(name, &e),
    }
}
