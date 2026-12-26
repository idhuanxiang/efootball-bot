@echo off
rem 构建 xinput1_3.dll / xinput1_4.dll 代理（同一份源码，两个 def）。
rem 需要 VS 2019/2022 Build Tools（x64 Native Tools）。本地没有 MSVC 时走 CI：
rem .github/workflows/xinput-proxy.yml（msys2 gcc，CI 产物为准）。
rem
rem 必须两个一起编：csproj 内嵌、设置页投放、CI 都是成对使用。只编 1_3 会让 1_4 留在旧二进制，
rem 两个代理行为分叉（游戏自身静态导入走 1_3，SDL2/中间件动态加载走 1_4）。
setlocal
rustc --edition=2021 emit-abi.rs -o emit-abi.exe || exit /b 1
emit-abi.exe pad_abi.generated.h || exit /b 1
cl /nologo /O2 /MT /LD /W4 /GS- /D_CRT_SECURE_NO_WARNINGS ^
   xinput1_3.c /link /DEF:xinput1_3.def /OUT:xinput1_3.dll kernel32.lib user32.lib
if errorlevel 1 exit /b 1
echo built: %CD%\xinput1_3.dll

cl /nologo /O2 /MT /LD /W4 /GS- /D_CRT_SECURE_NO_WARNINGS ^
   xinput1_3.c /link /DEF:xinput1_4.def /OUT:xinput1_4.dll kernel32.lib user32.lib
if errorlevel 1 exit /b 1
echo built: %CD%\xinput1_4.dll
