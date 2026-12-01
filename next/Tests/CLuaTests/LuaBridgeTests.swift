import CLua
import Testing

@Test func runsPluginChunkThroughSwiftBridge() throws {
    let state = try #require(luaL_newstate())
    defer { lua_close(state) }
    clua_openlibs(state)

    let script = """
    local zero = -0.0
    assert(1 / (zero - 0) == -math.huge)
    for i = 1, 0.0/0.0, -1 do return 0 end
    return math.floor(42.5)
    """
    let loaded = script.withCString { clua_loadbuffer(state, $0, script.utf8.count, "@plugin.lua") }
    try #require(loaded == LUA_OK)
    let called = clua_pcall(state, 0, 1, 0)
    try #require(called == LUA_OK)
    #expect(clua_tointeger(state, -1, nil) == 42)
}
