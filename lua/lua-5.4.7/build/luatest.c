#include "lua.h"
#include "lualib.h"
#include "lauxlib.h"
#include <stdio.h>
int main(void) {
    lua_State *L = luaL_newstate();
    luaL_openlibs(L);
    if (luaL_dostring(L, "return 6*7") == 0) {
        printf("lua says: %lld\n", (long long)lua_tointeger(L, -1));
    } else { printf("lua error\n"); }
    lua_close(L);
    return 0;
}
