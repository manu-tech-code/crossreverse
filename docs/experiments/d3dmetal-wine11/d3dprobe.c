/* Creates D3D11 and D3D12 devices, makes the GPU do one job with each,
 * then calls the function Pragmata died on. */
#define COBJMACROS
#define INITGUID
#include <windows.h>
#include <d3d11.h>
#include <d3d12.h>
#include <stdio.h>

static void say(const char *what, HRESULT hr)
{
    printf("%s: %s (0x%08lx)\n", what, SUCCEEDED(hr) ? "ok" : "FAILED", (unsigned long)hr);
    fflush(stdout);
}

static void test_d3d11(void)
{
    ID3D11Device *dev = NULL;
    ID3D11DeviceContext *ctx = NULL;
    D3D_FEATURE_LEVEL fl = 0;
    D3D11_TEXTURE2D_DESC td = {4, 4, 1, 1, DXGI_FORMAT_R8G8B8A8_UNORM, {1, 0},
                               D3D11_USAGE_DEFAULT, D3D11_BIND_RENDER_TARGET, 0, 0};
    ID3D11Texture2D *rt = NULL, *staging = NULL;
    ID3D11RenderTargetView *rtv = NULL;
    D3D11_MAPPED_SUBRESOURCE map;
    const float red[4] = {1, 0, 0, 1};
    HRESULT hr = D3D11CreateDevice(NULL, D3D_DRIVER_TYPE_HARDWARE, NULL, 0, NULL, 0,
                                   D3D11_SDK_VERSION, &dev, &fl, &ctx);
    say("d3d11 device", hr);
    if (FAILED(hr)) return;
    printf("d3d11 feature level: 0x%x\n", fl);
    if (FAILED(ID3D11Device_CreateTexture2D(dev, &td, NULL, &rt))) return;
    ID3D11Device_CreateRenderTargetView(dev, (ID3D11Resource *)rt, NULL, &rtv);
    td.Usage = D3D11_USAGE_STAGING;
    td.BindFlags = 0;
    td.CPUAccessFlags = D3D11_CPU_ACCESS_READ;
    ID3D11Device_CreateTexture2D(dev, &td, NULL, &staging);
    ID3D11DeviceContext_ClearRenderTargetView(ctx, rtv, red);
    ID3D11DeviceContext_CopyResource(ctx, (ID3D11Resource *)staging, (ID3D11Resource *)rt);
    hr = ID3D11DeviceContext_Map(ctx, (ID3D11Resource *)staging, 0, D3D11_MAP_READ, 0, &map);
    say("d3d11 read back", hr);
    if (SUCCEEDED(hr))
        printf("d3d11 pixel: 0x%08x (red is 0xff0000ff)\n", *(unsigned int *)map.pData);
    fflush(stdout);
}

static void test_d3d12(void)
{
    ID3D12Device *dev = NULL;
    ID3D12CommandQueue *queue = NULL;
    ID3D12Fence *fence = NULL;
    D3D12_COMMAND_QUEUE_DESC qd = {D3D12_COMMAND_LIST_TYPE_DIRECT, 0, 0, 0};
    HRESULT hr = D3D12CreateDevice(NULL, D3D_FEATURE_LEVEL_11_0, &IID_ID3D12Device, (void **)&dev);
    int i;
    say("d3d12 device", hr);
    if (FAILED(hr)) return;
    hr = ID3D12Device_CreateCommandQueue(dev, &qd, &IID_ID3D12CommandQueue, (void **)&queue);
    say("d3d12 queue", hr);
    if (FAILED(hr)) return;
    ID3D12Device_CreateFence(dev, 0, D3D12_FENCE_FLAG_NONE, &IID_ID3D12Fence, (void **)&fence);
    ID3D12CommandQueue_Signal(queue, fence, 1);
    for (i = 0; i < 200 && ID3D12Fence_GetCompletedValue(fence) < 1; i++) Sleep(10);
    printf("d3d12 gpu round trip: %s\n", ID3D12Fence_GetCompletedValue(fence) >= 1 ? "ok" : "FAILED");
    fflush(stdout);
}

int main(int argc, char **argv)
{
    typedef LONG (WINAPI *query_t)(void *);
    struct { UINT adapter; int type; void *data; UINT size; } q = {0};
    query_t query;

    test_d3d11();
    test_d3d12();
    query = (query_t)(void *)GetProcAddress(LoadLibraryA("gdi32.dll"), "D3DKMTQueryAdapterInfo");
    printf("D3DKMTQueryAdapterInfo: %s\n", query ? "calling" : "not exported");
    fflush(stdout);
    if (query) printf("D3DKMTQueryAdapterInfo returned 0x%08lx\n", (unsigned long)query(&q));
    printf("done\n");
    return 0;
}
