/* Where do the methods of a D3D11/D3D12 device live: in a Windows DLL, or in Mac code? */
#define COBJMACROS
#define INITGUID
#include <windows.h>
#include <d3d11.h>
#include <d3d12.h>
#include <stdio.h>
static void where(const char *name, void *fn)
{
    HMODULE m = NULL;
    char path[MAX_PATH] = "not in any Windows DLL (Mac code called directly)";
    if (GetModuleHandleExA(6, fn, &m) && m) GetModuleFileNameA(m, path, MAX_PATH);
    printf("%s method at %p: %s\n", name, fn, path);
}
int main(void)
{
    ID3D11Device *d11 = NULL;
    ID3D12Device *d12 = NULL;
    if (SUCCEEDED(D3D11CreateDevice(NULL, D3D_DRIVER_TYPE_HARDWARE, NULL, 0, NULL, 0, D3D11_SDK_VERSION, &d11, NULL, NULL)))
        where("d3d11", (void *)d11->lpVtbl->CreateBuffer);
    if (SUCCEEDED(D3D12CreateDevice(NULL, D3D_FEATURE_LEVEL_11_0, &IID_ID3D12Device, (void **)&d12)))
        where("d3d12", (void *)d12->lpVtbl->CreateCommandQueue);
    return 0;
}
