#pragma once

#include "config.hpp"
#include "concepts.hpp"
#include "method-utils.hpp"
#include "field-utils.hpp"
#include "unity-utils.hpp"

#include "beatsaber-hook/byref.hpp"
#include "beatsaber-hook/members.hpp"
#include "beatsaber-hook/types.hpp"
#include "beatsaber-hook/utils.hpp"

// TODO: Implement
template <typename T>
using ByRefConst = ::by_ref<T>;
