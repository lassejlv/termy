#pragma once

// .inc sources are also dependencies of Blood's native object cache.
static const char ui_shaders_msl[] = {
#embed "ui_types.metal.inc" suffix(,)
#embed "shaders.metal.inc" suffix(,)
    0
};
