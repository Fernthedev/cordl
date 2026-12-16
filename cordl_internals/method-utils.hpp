#pragma once

#include "config.hpp"
#include "internal.hpp"
#include "exceptions.hpp"

#include "beatsaber-hook/members.hpp"
#include "il2cpp-tabledefs.h"

#include <type_traits>
#include <sstream>
#include <array>
#include <bit>
#include <cstddef>
#include <utility>

namespace UnityEngine {
class Object;
}

namespace {
namespace cordl_internals {

#if defined(UNITY_6) && !defined(CORDL_NO_SHARED_GENERIC_INVOKE)
struct SharedGenericInvocation {
  MethodInfo const* method;
  void* object;
  void* result;
};

// Invoker for the void boundary method below: runs the method's real invoker,
// which writes the return value into our buffer. methodPointer is forwarded
// unchanged, including when it is null.
CORDL_HIDDEN inline void InvokeSharedGeneric(Il2CppMethodPointer, MethodInfo const*, void* object, void** arguments, void*) {
  // The invoker ABI passes our context through the void* object parameter.
  auto& call = *static_cast<SharedGenericInvocation*>(object);
  call.method->invoker_method(call.method->methodPointer, call.method, call.object, arguments, call.result);
}

template <typename TOut, typename T, typename... TArgs> CORDL_HIDDEN TOut RunSharedGenericValueMethod(T&& instance, MethodInfo const* method, TArgs&&... params) {
  ::i2c::functions::initialize();
  if (!method->invoker_method || (!method->methodPointer && !method->virtualMethodPointer)) {
    return ::i2c::result_or_throw<TOut>("Method pointer or shared invoker cannot be null");
  }
  // Reject a layout mismatch: the return type's value size must equal sizeof(TOut).
  auto* klass = ::i2c::functions::class_from_il2cpp_type(method->return_type);
  if (std::cmp_not_equal(::i2c::functions::class_value_size(klass, nullptr), sizeof(TOut))) {
    return ::i2c::result_or_throw<TOut>("Return type size does not match");
  }
  void* object = method->flags & METHOD_ATTRIBUTE_STATIC ? nullptr : ::i2c::to_object<false>(instance);
  std::array<void*, sizeof...(TArgs)> arguments{ ::i2c::to_object<false>(params)... };
  // Raw buffer the invoker writes the return value into; alignas(TOut) aligns it
  // like a real TOut so the bit_cast below is valid.
  alignas(TOut) std::array<std::byte, sizeof(TOut)> result{};
  SharedGenericInvocation call{ method, object, result.data() };

  // Invoke through a boundary method that returns void, so the result is not
  // boxed. Going through runtime_invoke keeps managed exception handling and
  // static class initialization. InvokeSharedGeneric then writes the real
  // return value into `result`.
  MethodInfo boundary{};
  boundary.name = method->name;
  boundary.klass = method->klass;
  boundary.flags = method->flags & METHOD_ATTRIBUTE_STATIC;
  boundary.return_type = ::i2c::type_of<void>();
  boundary.invoker_method = &InvokeSharedGeneric;

  Il2CppException* exception = nullptr;
  ::i2c::functions::runtime_invoke(&boundary, &call, arguments.data(), &exception);
  if (exception) {
    return ::i2c::result_or_throw<TOut>(fmt::format("Method: {} failed with an exception: {}", method->name, ::i2c::exception_to_string(exception)));
  }
  // Reinterpret the filled byte buffer as TOut, copying the bytes out.
  return std::bit_cast<TOut>(result);
}

#endif

template <typename TOut = void, typename T, typename... TArgs> CORDL_HIDDEN TOut RunMethodRethrow(T&& instance, MethodInfo const* method, TArgs&&... params) {
  CRASH_UNLESS(method);

  // do a null check for reference instance method calls
#ifndef NO_RUNTIME_INSTANCE_METHOD_NULL_CHECKS
  if constexpr (::i2c::type_check::ref_type<T>) {
    // get the instance value, regardless of if it is boxed or anything
    auto inst = ::i2c::to_object<false>(instance);

    if ((method->flags & METHOD_ATTRIBUTE_STATIC) == 0) { // method is instance method
      if (!inst) {
        // if inst evaluates false, we are dealing with a nullptr instance, and the instance method call is a bad idea
        std::stringstream str;
        // FIXME: should we use this string, or something else? log a stacktrace?
        str << "Instance was null for method call of ";
        str << method->klass->name;
        str << "::";
        str << method->name;
        throw NullException(str.str());
      }

#ifndef ALLOW_INVALID_UNITY_METHOD_CALLS
      if constexpr (std::is_convertible_v<T, UnityEngine::Object*>) {
        if (!::cordl_internals::read_cachedptr(static_cast<UnityEngine::Object*>(inst))) {
          // if cached ptr evaluates as false, we are dealing with an invalid unity instance, and the instance method call is a bad idea
          std::stringstream str;
          // FIXME: should we use this string, or something else? log a stacktrace?
          str << "Instance was null for method call of ";
          str << method->klass->name;
          str << "::";
          str << method->name;
          throw NullException(str.str());
        }
      }
#endif
    }
  }
#endif

  //   if constexpr (checkTypes && sizeof...(TArgs) > 0) { // param type check
  //     std::array<Il2CppType const*, sizeof...(TArgs)> types{ ExtractType(params)... };
  //     // TODO: check types array against types in methodinfo

  //     auto outType = ExtractType<TOut>();
  //     if (outType) {
  //       // TODO: check return type against methodinfo return type
  //     }
  //   }

#if defined(UNITY_6) && !defined(CORDL_NO_SHARED_GENERIC_INVOKE)
  // Fast path for value-type returns from fully shared generic methods: write
  // the result into a stack buffer instead of boxing it. Everything else,
  // including void and reference returns, falls through to i2c::run_method.
  //
  // TODO: move this into beatsaber-hook's run_method so it is shared.
  //
  // Only trivially-copyable value types with a plain native layout can be copied
  // out with bit_cast. Wrapper value types, byref returns and open generics stay
  // on the normal path.
  if constexpr (::i2c::type_check::value_type<TOut> && std::is_trivially_copyable_v<TOut> && !::i2c::type_check::wrapper_type<TOut>) {
    if (method->has_full_generic_sharing_signature && !method->is_generic && !method->return_type->byref && method->return_type->valuetype) {
      return RunSharedGenericValueMethod<TOut>(std::forward<T>(instance), method, std::forward<TArgs>(params)...);
    }
  }
#endif
  return ::i2c::run_method<TOut>(std::forward<T>(instance), method, std::forward<TArgs>(params)...);
}

/// @brief gets the value out of an i2c::result, or throws with the reason it failed
template <typename T>
CORDL_HIDDEN ::i2c::remove_result_t<T> unwrap_result(T result) {
  if constexpr (::i2c::is_result_v<T>) {
    if (!result) throw ::i2c::trace_exception(std::move(result).error());
    return *result;
  } else {
    return result;
  }
}
} // namespace cordl_internals
} // end anonymous namespace
