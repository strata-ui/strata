# strata_qt: the shared Qt core (spec 19.8). Built against the oldest supported Qt 6 minor
# version with public API only; it never links the Strata core.
cmake_minimum_required(VERSION 3.21)
project(strata_qt VERSION 0.1.0 LANGUAGES CXX)

set(CMAKE_CXX_STANDARD 17)
set(CMAKE_CXX_STANDARD_REQUIRED ON)
set(CMAKE_AUTOMOC ON)

find_package(Qt6 6.5 REQUIRED COMPONENTS Core Gui Widgets)

add_library(strata_qt SHARED
    include/strata_qt.h
    include/strata_qt.hpp
    src/host.h
    src/strata_qt.cpp
)
target_include_directories(strata_qt
    PUBLIC ${CMAKE_CURRENT_SOURCE_DIR}/include ${CMAKE_CURRENT_SOURCE_DIR}/../../core/include
)
target_compile_definitions(strata_qt PRIVATE STRATA_QT_BUILD QT_NO_KEYWORDS_DEPRECATED)
target_link_libraries(strata_qt PRIVATE Qt6::Core Qt6::Gui Qt6::Widgets)
set_target_properties(strata_qt PROPERTIES CXX_VISIBILITY_PRESET hidden)
if(MSVC)
    target_compile_options(strata_qt PRIVATE /W4 /permissive- /utf-8)
else()
    target_compile_options(strata_qt PRIVATE -Wall -Wextra)
endif()

# The C++ API against a built Strata core (spec 19.8 "C++"): STRATA_CORE_LIBRARY names its
# link library (strata.dll.lib, libstrata.so, libstrata.dylib).
option(STRATA_QT_TESTS "Build the C++ API test (needs STRATA_CORE_LIBRARY)" OFF)
if(STRATA_QT_TESTS)
    find_package(Qt6 6.5 REQUIRED COMPONENTS Test)
    enable_testing()
    add_executable(strata_qt_cpp_test tests/cpp_api.cpp)
    target_link_libraries(strata_qt_cpp_test PRIVATE strata_qt ${STRATA_CORE_LIBRARY}
        Qt6::Core Qt6::Gui Qt6::Widgets Qt6::Test)
    add_test(NAME strata_qt_cpp_test COMMAND strata_qt_cpp_test)
endif()
