//! Helpers shared by every generated binding. cordl writes this directory
//! into the crate as `src/__cordl/`; edit `cordl_internals_rs/glue/` in
//! cordl instead.
//!
//! The generated files call the macros here instead of spelling out each
//! lookup and trait impl. That keeps the source small, which is what
//! rust-analyzer's memory use and rustc's parse time grow with.
//!
//! The macros are `macro_rules!`, not proc macros, so rust-analyzer expands
//! them even with proc macros turned off.
//!
//! The functions the macros call come in two builds with the same API:
//!
//! - `dev.rs`, for debug builds: no inline hints, so each function is
//!   compiled once and shared, not copied into every codegen unit that
//!   calls it.
//! - `release.rs`, for release builds: the cached fast path is inlined
//!   into each generated method, and the first lookup is kept out of line.
//!
//! Release builds use `release.rs`. The `release_glue` feature makes debug
//! builds use it too, such as to profile one.

use std::any::TypeId;
use std::collections::HashMap;
use std::fmt::Debug;
use std::sync::{LazyLock, OnceLock, RwLock};

use quest_hook::libil2cpp::{Generics, Il2CppClass, MethodInfo, Type};

// Pick the dev or release build of the functions; both have the same API.
#[cfg(not(any(feature = "release_glue", not(debug_assertions))))]
mod dev;
#[cfg(not(any(feature = "release_glue", not(debug_assertions))))]
pub use dev::*;

#[cfg(any(feature = "release_glue", not(debug_assertions)))]
mod release;
#[cfg(any(feature = "release_glue", not(debug_assertions)))]
pub use release::*;

/// Glob-imported by every generated file. Items a file defines itself take
/// priority over a glob import, so a C# type with the same name still wins.
pub mod prelude {
    pub use super::CordlArg;
    pub use quest_hook::libil2cpp as __il;
}

/// The bounds a generic argument needs to be passed to or returned from
/// IL2CPP: `Type + Argument + Returned`.
pub trait CordlArg:
    Type + quest_hook::libil2cpp::Argument + quest_hook::libil2cpp::Returned
{
}
impl<T: Type + quest_hook::libil2cpp::Argument + quest_hook::libil2cpp::Returned> CordlArg for T {}

/// Finds a method the first time it is called: `(is_static, name)`.
///
/// A plain function pointer rather than a closure, so that the caches below
/// are not generic. A closure would compile `OnceLock::get_or_init` again
/// for every generated method.
pub type FindMethod = fn(bool, &'static str) -> &'static MethodInfo;

/// Where a method stays cached after its first lookup.
pub trait MethodCache: Sync {
    /// `key` tells generic instantiations apart. [`M`] ignores it.
    fn lookup(
        &'static self,
        key: TypeId,
        find: FindMethod,
        is_static: bool,
        name: &'static str,
    ) -> &'static MethodInfo;
}

/// Cache for a method whose lookup is the same every call: neither its
/// declaring type nor the method itself is generic.
///
/// Each generated method declares one as a `static`. The name is one letter
/// because `cordl_call!` writes it into every method. Starts empty, and
/// holds the `MethodInfo` after the first call.
pub struct M(OnceLock<&'static MethodInfo>);

impl M {
    /// `const`, so it can initialize a `static`.
    #[allow(clippy::new_without_default)]
    pub const fn new() -> Self {
        Self(OnceLock::new())
    }
}

/// "Generic M": cache for a method of a generic type, or a generic method.
/// A `static` in a generic function is shared by every instantiation, so
/// this keys each one by the `TypeId` of `(Self, G)`.
pub struct GM(TypeMap<MethodInfo>);

impl GM {
    /// `const`, so it can initialize a `static`. Allocates on first use.
    #[allow(clippy::new_without_default)]
    pub const fn new() -> Self {
        Self(TypeMap::new())
    }
}

// `M`'s impl is in dev.rs/release.rs, which inline it differently.
impl MethodCache for GM {
    fn lookup(
        &'static self,
        key: TypeId,
        find: FindMethod,
        is_static: bool,
        name: &'static str,
    ) -> &'static MethodInfo {
        self.0.get(key, || find(is_static, name))
    }
}

/// Values found once for each closed type, keyed by its `TypeId`. Not
/// generic, so it is compiled once.
pub struct TypeMap<T: 'static>(LazyLock<RwLock<HashMap<TypeId, &'static T>>>);

impl<T: 'static> TypeMap<T> {
    /// `const`, so it can initialize a `static`. The map is made on first use.
    pub const fn new() -> Self {
        Self(LazyLock::new(RwLock::default))
    }

    /// Returns the value stored for `key`, calling `init` to find it the
    /// first time. Readers share the lock; only a miss takes it to write.
    fn get(&self, key: TypeId, init: impl FnOnce() -> &'static T) -> &'static T {
        if let Some(value) = self.0.read().unwrap().get(&key) {
            return value;
        }
        // Resolving a class or method can itself need another
        // instantiation, so don't hold the lock while doing it. If two
        // threads race, the first value stored wins.
        let value = init();
        *self.0.write().unwrap().entry(key).or_insert(value)
    }
}

/// Cache for `Type::class` of a class that is not generic. Each `Type`
/// impl declares one as a `static`, like [`M`] for methods.
pub type ClassCache = OnceLock<&'static Il2CppClass>;

/// `Type::class` of a class that is not generic.
pub fn class(cache: &'static ClassCache, namespace: &'static str, name: &'static str) -> &'static Il2CppClass {
    cache.get_or_init(|| find_class(namespace, name))
}

/// Cache for `Type::class` of a generic class, per instantiation, like
/// [`GM`] for methods. Keyed by the `TypeId` of the closed type.
pub type GenericClassCache = TypeMap<Il2CppClass>;

/// `Type::class` of the generic class `T`, instantiated with `G`.
pub fn generic_class<T: 'static, G: Generics + 'static>(
    cache: &'static GenericClassCache,
    namespace: &'static str,
    name: &'static str,
) -> &'static Il2CppClass {
    generic_class_by_id(cache, TypeId::of::<T>(), find_generic_class::<G>, namespace, name)
}

// The non-generic half of `generic_class`, so that it compiles once.
fn generic_class_by_id(
    cache: &'static GenericClassCache,
    key: TypeId,
    find: fn(&str, &str) -> &'static Il2CppClass,
    namespace: &'static str,
    name: &'static str,
) -> &'static Il2CppClass {
    cache.get(key, || find(namespace, name))
}

/// Looks up a class by namespace and name.
#[inline(never)]
pub fn find_class(namespace: &str, name: &str) -> &'static Il2CppClass {
    Il2CppClass::find(namespace, name).unwrap_or_else(|| no_class(namespace, name))
}

/// [`find_class`] for a generic class, instantiated with `G`.
#[inline(never)]
pub fn find_generic_class<G: Generics + 'static>(
    namespace: &str,
    name: &str,
) -> &'static Il2CppClass {
    match find_class(namespace, name).make_generic::<G>() {
        Ok(Some(class)) => class,
        Ok(None) => no_generic_class(namespace, name),
        Err(e) => generic_class_failed(namespace, name, &e),
    }
}

// The panics live in these functions, out of line, so that formatting them
// is compiled once instead of in every generated method.

#[cold]
#[inline(never)]
pub(crate) fn no_method(class: &Il2CppClass, name: &str, n: usize, e: &dyn Debug) -> ! {
    panic!("no matching methods found for non-void {class}.{name}({n}) Cause: {e:?}")
}

#[cold]
#[inline(never)]
pub(crate) fn no_constructor(class: &Il2CppClass, e: &dyn Debug) -> ! {
    panic!("no matching constructor found for {class}(...) Cause: {e:?}")
}

#[cold]
#[inline(never)]
pub(crate) fn no_slot(slot: u16, name: &str) -> ! {
    panic!("no vtable method found for slot {slot} of {name}")
}

#[cold]
#[inline(never)]
pub(crate) fn no_generic_method(name: &str) -> ! {
    panic!("generic method instantiation returned no method for {name}")
}

#[cold]
#[inline(never)]
pub(crate) fn generic_method_failed(name: &str, e: &dyn Debug) -> ! {
    panic!("failed to instantiate generic method {name}: {e:?}")
}

#[cold]
#[inline(never)]
fn no_class(namespace: &str, name: &str) -> ! {
    panic!("Class {namespace}.{name} not found")
}

#[cold]
#[inline(never)]
fn no_generic_class(namespace: &str, name: &str) -> ! {
    panic!("generic class instantiation returned no class for {namespace}.{name}")
}

#[cold]
#[inline(never)]
fn generic_class_failed(namespace: &str, name: &str, e: &dyn Debug) -> ! {
    panic!("failed to instantiate generic class {namespace}.{name}: {e:?}")
}

/// The body of a generated method or constructor.
///
/// - `inst`/`stat`: instance or static method, found by name and signature.
/// - `virt`/`vval`: virtual or interface method on a reference or value
///   type, found by vtable slot.
/// - `new`: constructor.
///
/// A `g` prefix (`ginst`, `gstat`, `gnew`) caches per instantiation, for
/// generic types and generic methods. `<G>` gives the method's own generic
/// arguments.
///
/// Each arm declares the method's own cache `static`, then calls the glue.
/// `Self` is the generated type: macro bodies see the caller's `Self`. The
/// `_`s are inferred from the arguments and the return type.
macro_rules! cordl_call {
    (inst $(<$g:ty>)? $name:literal, $this:expr, $args:expr) => {{
        static M: $crate::__cordl::M = $crate::__cordl::M::new();
        $crate::__cordl::call::<Self, ($($g)?), _, _, _, _>(&M, false, $name, $this, $args)
    }};
    (ginst $(<$g:ty>)? $name:literal, $this:expr, $args:expr) => {{
        static M: $crate::__cordl::GM = $crate::__cordl::GM::new();
        $crate::__cordl::call::<Self, ($($g)?), _, _, _, _>(&M, false, $name, $this, $args)
    }};
    (stat $(<$g:ty>)? $name:literal, $args:expr) => {{
        static M: $crate::__cordl::M = $crate::__cordl::M::new();
        $crate::__cordl::call::<Self, ($($g)?), _, _, _, _>(&M, true, $name, (), $args)
    }};
    (gstat $(<$g:ty>)? $name:literal, $args:expr) => {{
        static M: $crate::__cordl::GM = $crate::__cordl::GM::new();
        $crate::__cordl::call::<Self, ($($g)?), _, _, _, _>(&M, true, $name, (), $args)
    }};
    // Virtual calls look the method up every call, so they have no cache.
    (virt $(<$g:ty>)? $slot:literal, $name:literal, $this:expr, $args:expr) => {
        $crate::__cordl::call_virtual::<Self, ($($g)?), _, _, _>($slot, $name, $this, $args)
    };
    (vval $(<$g:ty>)? $slot:literal, $name:literal, $this:expr, $args:expr) => {
        $crate::__cordl::call_virtual_value::<Self, ($($g)?), _, _, _, _>(
            $slot, $name, $this, $args,
        )
    };
    (new $(<$g:ty>)? $args:expr) => {{
        static M: $crate::__cordl::M = $crate::__cordl::M::new();
        $crate::__cordl::construct::<Self, ($($g)?), _, _>(&M, $args)
    }};
    (gnew $(<$g:ty>)? $args:expr) => {{
        static M: $crate::__cordl::GM = $crate::__cordl::GM::new();
        $crate::__cordl::construct::<Self, ($($g)?), _, _>(&M, $args)
    }};
}

/// `Type::class`, cached once, or per instantiation for a generic class.
///
/// The `fn`s these glue macros write are `#[inline]`, like the generated
/// methods: they compile only in the crates that call them.
macro_rules! cordl_class_fn {
    ([] $ns:literal, $name:literal) => {
        #[inline]
        fn class() -> &'static ::quest_hook::libil2cpp::Il2CppClass {
            static CLASS: $crate::__cordl::ClassCache = $crate::__cordl::ClassCache::new();
            $crate::__cordl::class(&CLASS, $ns, $name)
        }
    };
    ([$($g:ident),+] $ns:literal, $name:literal) => {
        #[inline]
        fn class() -> &'static ::quest_hook::libil2cpp::Il2CppClass {
            static CLASS: $crate::__cordl::GenericClassCache =
                $crate::__cordl::GenericClassCache::new();
            $crate::__cordl::generic_class::<Self, ($($g),+)>(&CLASS, $ns, $name)
        }
    };
}

/// `Type` for a C# reference type (class or interface).
///
/// `[T, U]` lists the type's generic parameters (empty if it has none).
/// The other glue macros take them the same way.
macro_rules! cordl_ref_type {
    ([$($g:ident),*] $ty:ty, $ns:literal, $name:literal) => {
        unsafe impl<$($g: ::quest_hook::libil2cpp::Type),*> ::quest_hook::libil2cpp::Type for $ty {
            type Held<'a> = ::std::option::Option<&'a mut Self>;
            type HeldRaw = *mut Self;
            const NAMESPACE: &'static str = $ns;
            const CLASS_NAME: &'static str = $name;

            cordl_class_fn!([$($g),*] $ns, $name);

            #[inline]

            fn matches_reference_argument(ty: &::quest_hook::libil2cpp::Il2CppType) -> bool {
                ty.class()
                    .is_assignable_from(<Self as ::quest_hook::libil2cpp::Type>::class())
            }
            #[inline]
            fn matches_value_argument(_: &::quest_hook::libil2cpp::Il2CppType) -> bool {
                false
            }
            #[inline]
            fn matches_reference_parameter(ty: &::quest_hook::libil2cpp::Il2CppType) -> bool {
                <Self as ::quest_hook::libil2cpp::Type>::class().is_assignable_from(ty.class())
            }
            #[inline]
            fn matches_value_parameter(_: &::quest_hook::libil2cpp::Il2CppType) -> bool {
                false
            }
        }
    };
}

/// `Type`, `Argument`, `Parameter`, `Returned` and `Return` for a C# value
/// type or enum.
macro_rules! cordl_value_type {
    ([$($g:ident),*] $ty:ty, $ns:literal, $name:literal) => {
        unsafe impl<$($g: ::quest_hook::libil2cpp::Type),*> ::quest_hook::libil2cpp::Type for $ty {
            type Held<'a> = Self;
            type HeldRaw = Self;
            const NAMESPACE: &'static str = $ns;
            const CLASS_NAME: &'static str = $name;

            cordl_class_fn!([$($g),*] $ns, $name);

            #[inline]

            fn matches_value_argument(ty: &::quest_hook::libil2cpp::Il2CppType) -> bool {
                !ty.is_ref()
                    && ty
                        .class()
                        .is_assignable_from(<Self as ::quest_hook::libil2cpp::Type>::class())
            }
            #[inline]
            fn matches_reference_argument(ty: &::quest_hook::libil2cpp::Il2CppType) -> bool {
                ty.is_ref()
                    && ty
                        .class()
                        .is_assignable_from(<Self as ::quest_hook::libil2cpp::Type>::class())
            }
            #[inline]
            fn matches_value_parameter(ty: &::quest_hook::libil2cpp::Il2CppType) -> bool {
                !ty.is_ref()
                    && <Self as ::quest_hook::libil2cpp::Type>::class()
                        .is_assignable_from(ty.class())
            }
            #[inline]
            fn matches_reference_parameter(ty: &::quest_hook::libil2cpp::Il2CppType) -> bool {
                ty.is_ref()
                    && <Self as ::quest_hook::libil2cpp::Type>::class()
                        .is_assignable_from(ty.class())
            }
        }

        unsafe impl<$($g: ::quest_hook::libil2cpp::Type),*> ::quest_hook::libil2cpp::Argument for $ty {
            type Type = Self;
            #[inline]
            fn matches(ty: &::quest_hook::libil2cpp::Il2CppType) -> bool {
                <Self as ::quest_hook::libil2cpp::Type>::matches_value_argument(ty)
            }
            #[inline]
            fn class() -> &'static ::quest_hook::libil2cpp::Il2CppClass {
                <Self as ::quest_hook::libil2cpp::Type>::class()
            }
            #[inline]
            fn invokable(&mut self) -> *mut ::std::ffi::c_void {
                self as *mut Self as *mut ::std::ffi::c_void
            }
        }

        unsafe impl<$($g: ::quest_hook::libil2cpp::Type),*> ::quest_hook::libil2cpp::Parameter for $ty {
            type Actual = Self;
            #[inline]
            fn matches(ty: &::quest_hook::libil2cpp::Il2CppType) -> bool {
                <Self as ::quest_hook::libil2cpp::Type>::matches_value_parameter(ty)
            }
            #[inline]
            fn class() -> &'static ::quest_hook::libil2cpp::Il2CppClass {
                <Self as ::quest_hook::libil2cpp::Type>::class()
            }
            #[inline]
            fn from_actual(actual: Self) -> Self {
                actual
            }
            #[inline]
            fn into_actual(self) -> Self {
                self
            }
        }

        unsafe impl<$($g: ::quest_hook::libil2cpp::Type),*> ::quest_hook::libil2cpp::Returned for $ty {
            type Type = Self;
            #[inline]
            fn matches(ty: &::quest_hook::libil2cpp::Il2CppType) -> bool {
                <Self as ::quest_hook::libil2cpp::Type>::matches_returned(ty)
            }
            #[inline]
            fn from_object(object: ::std::option::Option<&mut ::quest_hook::libil2cpp::Il2CppObject>) -> Self {
                unsafe {
                    ::quest_hook::libil2cpp::raw::unbox(::quest_hook::libil2cpp::WrapRaw::raw(
                        object.unwrap(),
                    ))
                }
            }
        }

        unsafe impl<$($g: ::quest_hook::libil2cpp::Type),*> ::quest_hook::libil2cpp::Return for $ty {
            type Actual = Self;
            #[inline]
            fn matches(ty: &::quest_hook::libil2cpp::Il2CppType) -> bool {
                <Self as ::quest_hook::libil2cpp::Type>::matches_return(ty)
            }
            #[inline]
            fn into_actual(self) -> Self {
                self
            }
            #[inline]
            fn from_actual(actual: Self) -> Self {
                actual
            }
        }
    };
}

/// `ThisArgument` for a C# struct, so its methods can be called on it.
macro_rules! cordl_this_arg {
    ([$($g:ident),*] $ty:ty) => {
        unsafe impl<$($g: ::quest_hook::libil2cpp::Type),*> ::quest_hook::libil2cpp::ThisArgument for $ty {
            type Type = Self;
            #[inline]
            fn matches_method(method: &::quest_hook::libil2cpp::MethodInfo) -> bool {
                <Self as ::quest_hook::libil2cpp::Type>::matches_this_argument(method)
            }
            #[inline]
            fn invokable(&mut self) -> *mut ::std::ffi::c_void {
                <&mut Self as ::quest_hook::libil2cpp::ThisArgument>::invokable(&mut &mut *self)
            }
        }
    };
}

/// `AsRef`/`AsMut<Il2CppObject>`, through the parent field. quest_hook
/// implements `RefType` for any type with these.
macro_rules! cordl_object {
    ([$($g:ident),*] $ty:ty) => {
        impl<$($g: ::quest_hook::libil2cpp::Type),*> ::std::convert::AsRef<::quest_hook::libil2cpp::Il2CppObject> for $ty {
            #[inline]
            fn as_ref(&self) -> &::quest_hook::libil2cpp::Il2CppObject {
                ::std::convert::AsRef::<::quest_hook::libil2cpp::Il2CppObject>::as_ref(&self.__cordl_parent)
            }
        }
        impl<$($g: ::quest_hook::libil2cpp::Type),*> ::std::convert::AsMut<::quest_hook::libil2cpp::Il2CppObject> for $ty {
            #[inline]
            fn as_mut(&mut self) -> &mut ::quest_hook::libil2cpp::Il2CppObject {
                ::std::convert::AsMut::<::quest_hook::libil2cpp::Il2CppObject>::as_mut(&mut self.__cordl_parent)
            }
        }
    };
}

/// `Deref`/`DerefMut` to the parent class.
macro_rules! cordl_deref {
    ([$($g:ident),*] $ty:ty => $parent:ty) => {
        impl<$($g: ::quest_hook::libil2cpp::Type),*> ::std::ops::Deref for $ty {
            type Target = $parent;
            #[inline]
            fn deref(&self) -> &$parent {
                &self.__cordl_parent
            }
        }
        impl<$($g: ::quest_hook::libil2cpp::Type),*> ::std::ops::DerefMut for $ty {
            #[inline]
            fn deref_mut(&mut self) -> &mut $parent {
                &mut self.__cordl_parent
            }
        }
    };
}

/// `AsRef`/`AsMut` to an interface the type implements. The metadata says
/// the type implements it, so reinterpreting the reference is sound.
macro_rules! cordl_iface {
    ([$($g:ident),*] $ty:ty => $iface:ty) => {
        impl<$($g: ::quest_hook::libil2cpp::Type),*> ::std::convert::AsRef<$iface> for $ty {
            #[inline]
            fn as_ref(&self) -> &$iface {
                unsafe { ::std::mem::transmute(self) }
            }
        }
        impl<$($g: ::quest_hook::libil2cpp::Type),*> ::std::convert::AsMut<$iface> for $ty {
            #[inline]
            fn as_mut(&mut self) -> &mut $iface {
                unsafe { ::std::mem::transmute(self) }
            }
        }
    };
}
