# The speech engine's program (docs/features/voice-and-meetings.md, D40), built
# from whisper.cpp's source at the commit in source.json:
# scripts/dictate-build.sh. Everything in it that would download something or
# isn't needed is off.
cmake_minimum_required(VERSION 3.20)
project(aitvaras-dictate C CXX)

set(WHISPER_SOURCE "" CACHE PATH "whisper.cpp at the pinned commit")

set(CMAKE_CXX_STANDARD 17)
set(CMAKE_CXX_STANDARD_REQUIRED ON)
set(CMAKE_POSITION_INDEPENDENT_CODE ON)
set(FETCHCONTENT_FULLY_DISCONNECTED ON CACHE BOOL "" FORCE)
set(BUILD_SHARED_LIBS OFF CACHE BOOL "" FORCE)
set(WHISPER_BUILD_TESTS OFF CACHE BOOL "" FORCE)
set(WHISPER_BUILD_EXAMPLES OFF CACHE BOOL "" FORCE)
set(WHISPER_BUILD_SERVER OFF CACHE BOOL "" FORCE)
# The same on every device, not for the one it is built on.
set(GGML_NATIVE OFF CACHE BOOL "" FORCE)
set(GGML_OPENMP OFF CACHE BOOL "" FORCE)
set(GGML_BLAS OFF CACHE BOOL "" FORCE)
set(GGML_CPU_KLEIDIAI OFF CACHE BOOL "" FORCE)
if(APPLE)
    # Its shaders are part of the program.
    set(GGML_METAL ON CACHE BOOL "" FORCE)
    set(GGML_METAL_EMBED_LIBRARY ON CACHE BOOL "" FORCE)
endif()

add_subdirectory("${WHISPER_SOURCE}" whisper EXCLUDE_FROM_ALL)
add_executable(aitvaras-dictate main.cpp)
target_compile_options(aitvaras-dictate PRIVATE -Wall -Wextra -Werror)
target_link_libraries(aitvaras-dictate PRIVATE parakeet)
if(APPLE)
    # An identifier of its own, so macOS keeps its compiled shaders in a folder
    # of its own: the only one its sandbox lets it write (src/engine.rs).
    target_link_options(aitvaras-dictate PRIVATE
        "LINKER:-sectcreate,__TEXT,__info_plist,${CMAKE_CURRENT_SOURCE_DIR}/Info.plist")
endif()
