cmake_minimum_required(VERSION 3.16)
project(fcitx5-orot VERSION 0.7.1 LANGUAGES C CXX)

find_package(ECM REQUIRED 1.0.0)
set(CMAKE_MODULE_PATH ${ECM_MODULE_PATH} ${CMAKE_MODULE_PATH})
include(GNUInstallDirs)
find_package(Fcitx5Core 5.1.0 REQUIRED)
include("${FCITX_INSTALL_CMAKECONFIG_DIR}/Fcitx5Utils/Fcitx5CompilerSettings.cmake")

set(REPO "${CMAKE_CURRENT_SOURCE_DIR}/../..")
set(CARGO_DIR "${CMAKE_CURRENT_BINARY_DIR}/cargo")
set(OROT_LIB "${CARGO_DIR}/release/liborot_ffi.a")
# 변경 여부는 cargo가 판단하므로 매번 부른다
add_custom_target(orot_ffi
    COMMAND ${CMAKE_COMMAND} -E env --unset=MAKEFLAGS --unset=MFLAGS cargo build --release -p orot-ffi --manifest-path "${REPO}/Cargo.toml" --target-dir "${CARGO_DIR}"
    BYPRODUCTS "${OROT_LIB}")

add_library(orot MODULE orot.cpp)
add_dependencies(orot orot_ffi)
target_include_directories(orot PRIVATE "${REPO}/crates/orot-ffi/include")
target_compile_definitions(orot PRIVATE
    OROT_MODEL="${CMAKE_INSTALL_FULL_DATADIR}/orot/model.orot"
    OROT_PACKS="${CMAKE_INSTALL_FULL_DATADIR}/orot/packs")
target_link_libraries(orot PRIVATE Fcitx5::Core Fcitx5::Config "${OROT_LIB}" pthread dl m)
target_link_options(orot PRIVATE -Wl,--exclude-libs,ALL)

configure_file(orot-addon.conf.in orot-addon.conf @ONLY)
install(TARGETS orot DESTINATION "${CMAKE_INSTALL_LIBDIR}/fcitx5")
install(FILES "${CMAKE_CURRENT_BINARY_DIR}/orot-addon.conf" RENAME orot.conf DESTINATION "${FCITX_INSTALL_PKGDATADIR}/addon")
install(FILES orot.conf DESTINATION "${FCITX_INSTALL_PKGDATADIR}/inputmethod")
install(FILES "${REPO}/models/model.orot" DESTINATION "${CMAKE_INSTALL_DATADIR}/orot")
install(FILES
    "${REPO}/models/packs/ko.opack"
    "${REPO}/models/packs/en.opack"
    "${REPO}/models/packs/ja.opack"
    "${REPO}/models/packs/zh.opack"
    DESTINATION "${CMAKE_INSTALL_DATADIR}/orot/packs")

option(ENABLE_TEST "Build tests (needs the fcitx5 test frontend)" OFF)
if (ENABLE_TEST)
    enable_testing()
    find_package(Fcitx5Module REQUIRED COMPONENTS TestFrontend)
    add_executable(testorot test/testorot.cpp)
    add_dependencies(testorot orot)
    target_link_libraries(testorot Fcitx5::Core Fcitx5::Module::TestFrontend)
    target_compile_definitions(testorot PRIVATE BINARY_DIR="${CMAKE_CURRENT_BINARY_DIR}")
    set(DATA "${CMAKE_CURRENT_BINARY_DIR}/data")
    configure_file("${CMAKE_CURRENT_BINARY_DIR}/orot-addon.conf" "${DATA}/addon/orot.conf" COPYONLY)
    configure_file(orot.conf "${DATA}/inputmethod/orot.conf" COPYONLY)
    configure_file("${REPO}/models/model.orot" "${CMAKE_CURRENT_BINARY_DIR}/home-model/orot/model.orot" COPYONLY)
    foreach(pack ko en ja zh)
        configure_file("${REPO}/models/packs/${pack}.opack" "${CMAKE_CURRENT_BINARY_DIR}/home-model/orot/packs/${pack}.opack" COPYONLY)
    endforeach()
    # 깨진 모델: 모델 없이도 두벌식과 한/영 전환은 되어야 한다
    file(WRITE "${CMAKE_CURRENT_BINARY_DIR}/home-broken/orot/model.orot" "OROT3BIN")
    add_test(NAME with_model COMMAND testorot model)
    add_test(NAME broken_model COMMAND testorot broken)
endif ()

set(CPACK_GENERATOR DEB)
set(CPACK_DEBIAN_PACKAGE_MAINTAINER "Orot")
set(CPACK_PACKAGE_DESCRIPTION_SUMMARY "Orot Korean/English input method for Fcitx5")
set(CPACK_PACKAGE_HOMEPAGE_URL "https://cree1116.github.io/orot/")
set(CPACK_DEBIAN_PACKAGE_DEPENDS "fcitx5")
set(CPACK_DEBIAN_PACKAGE_SHLIBDEPS ON)
set(CPACK_DEBIAN_FILE_NAME DEB-DEFAULT)
set(CPACK_STRIP_FILES ON)
include(CPack)
