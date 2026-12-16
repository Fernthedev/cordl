#pragma once

#include "config.hpp"
#include "internal.hpp"
#include "exceptions.hpp"

#include "beatsaber-hook/shared/members.hpp"
#include "il2cpp-tabledefs.h"

#include <type_traits>
#include <sstream>

namespace UnityEngine {
class Object;
}

namespace {
namespace cordl_internals {

template <typename TOut = void, typename T, typename... TArgs>
CORDL_HIDDEN TOut RunMethodRethrow(T&& instance, MethodInfo const* method, TArgs&&... params) {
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

  return ::i2c::run_method<TOut>(std::forward<T>(instance), method, std::forward<TArgs>(params)...);
}

/// @brief gets the value out of an i2c::result, throwing the reason it failed
///
/// beatsaber-hook 10 has make_generic report a failed inflation as an i2c::result whose error says why
/// (not a generic method, an argument without a System.Type, MakeGenericMethod refusing, ...), so the
/// error is thrown as the same i2c::trace_exception THROW_UNLESS threw rather than being dropped. An
/// older beatsaber-hook hands back the value itself, which passes through unchanged.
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
