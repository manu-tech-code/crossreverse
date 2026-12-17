/* Draws to a real (small) window through a swap chain, D3D11 then D3D12. */
#define COBJMACROS
#define INITGUID
#include <windows.h>
#include <d3d11.h>
#include <d3d12.h>
#include <dxgi1_4.h>
#include <stdio.h>
#define SAY(what, hr) (printf("%s: %s (0x%08lx)\n", what, SUCCEEDED(hr) ? "ok" : "FAILED", (unsigned long)(hr)), fflush(stdout))
static void pump(void) { MSG m; while (PeekMessageA(&m, 0, 0, 0, PM_REMOVE)) DispatchMessageA(&m); }
static void draw12(ID3D12Device *d, ID3D12CommandQueue *q, IDXGISwapChain3 *sc)
{
    ID3D12CommandAllocator *al; ID3D12GraphicsCommandList *cl; ID3D12DescriptorHeap *heap; ID3D12Fence *fence; ID3D12Resource *bb[2];
    D3D12_DESCRIPTOR_HEAP_DESC hd = {D3D12_DESCRIPTOR_HEAP_TYPE_RTV, 2, 0, 0};
    D3D12_CPU_DESCRIPTOR_HANDLE rtv[2]; const float blue[4] = {0, 0, 1, 1}; UINT inc, i, n = 0; HRESULT hr = S_OK;
    ID3D12Device_CreateCommandAllocator(d, D3D12_COMMAND_LIST_TYPE_DIRECT, &IID_ID3D12CommandAllocator, (void **)&al);
    ID3D12Device_CreateCommandList(d, 0, D3D12_COMMAND_LIST_TYPE_DIRECT, al, NULL, &IID_ID3D12GraphicsCommandList, (void **)&cl);
    ID3D12GraphicsCommandList_Close(cl);
    ID3D12Device_CreateDescriptorHeap(d, &hd, &IID_ID3D12DescriptorHeap, (void **)&heap);
    ID3D12Device_CreateFence(d, 0, 0, &IID_ID3D12Fence, (void **)&fence);
    inc = ID3D12Device_GetDescriptorHandleIncrementSize(d, D3D12_DESCRIPTOR_HEAP_TYPE_RTV);
    ((void (STDMETHODCALLTYPE *)(ID3D12DescriptorHeap *, D3D12_CPU_DESCRIPTOR_HANDLE *))heap->lpVtbl->GetCPUDescriptorHandleForHeapStart)(heap, &rtv[0]);
    rtv[1].ptr = rtv[0].ptr + inc;
    for (i = 0; i < 2; i++) { IDXGISwapChain3_GetBuffer(sc, i, &IID_ID3D12Resource, (void **)&bb[i]); ID3D12Device_CreateRenderTargetView(d, bb[i], NULL, rtv[i]); }
    for (n = 1; n <= 240; n++) {
        ID3D12CommandList *lists[1];
        D3D12_RESOURCE_BARRIER b = {0};
        i = IDXGISwapChain3_GetCurrentBackBufferIndex(sc);
        ID3D12CommandAllocator_Reset(al); ID3D12GraphicsCommandList_Reset(cl, al, NULL);
        b.Transition.pResource = bb[i]; b.Transition.StateBefore = D3D12_RESOURCE_STATE_PRESENT; b.Transition.StateAfter = D3D12_RESOURCE_STATE_RENDER_TARGET;
        ID3D12GraphicsCommandList_ResourceBarrier(cl, 1, &b);
        ID3D12GraphicsCommandList_ClearRenderTargetView(cl, rtv[i], blue, 0, NULL);
        b.Transition.StateBefore = D3D12_RESOURCE_STATE_RENDER_TARGET; b.Transition.StateAfter = D3D12_RESOURCE_STATE_PRESENT;
        ID3D12GraphicsCommandList_ResourceBarrier(cl, 1, &b);
        ID3D12GraphicsCommandList_Close(cl);
        lists[0] = (ID3D12CommandList *)cl; ID3D12CommandQueue_ExecuteCommandLists(q, 1, lists);
        hr = IDXGISwapChain3_Present(sc, 1, 0);
        ID3D12CommandQueue_Signal(q, fence, n);
        while (ID3D12Fence_GetCompletedValue(fence) < n) Sleep(1);
        Sleep(16); pump();
    }
    SAY("d3d12 present", hr);
}
int main(void)
{
    HWND w = CreateWindowA("STATIC", "CrossReverse test", WS_POPUP | WS_VISIBLE, 40, 40, 160, 120, 0, 0, 0, 0);
    ID3D11Device *d11; ID3D11DeviceContext *ctx; IDXGISwapChain *sc;
    DXGI_SWAP_CHAIN_DESC sd = {{160, 120, {0, 0}, DXGI_FORMAT_R8G8B8A8_UNORM, 0, 0}, {1, 0}, DXGI_USAGE_RENDER_TARGET_OUTPUT, 2, w, TRUE, DXGI_SWAP_EFFECT_FLIP_DISCARD, 0};
    ID3D12Device *d12; ID3D12CommandQueue *q; IDXGIFactory4 *f; IDXGISwapChain *sc12;
    D3D12_COMMAND_QUEUE_DESC qd = {D3D12_COMMAND_LIST_TYPE_DIRECT, 0, 0, 0};
    HRESULT hr;
    int i;
    printf("window: %s\n", w ? "ok" : "FAILED"); fflush(stdout);
    hr = D3D11CreateDeviceAndSwapChain(NULL, D3D_DRIVER_TYPE_HARDWARE, NULL, 0, NULL, 0, D3D11_SDK_VERSION, &sd, &sc, &d11, NULL, &ctx);
    SAY("d3d11 swap chain", hr);
    if (SUCCEEDED(hr)) { ID3D11Texture2D *bb; ID3D11RenderTargetView *rtv; const float green[4] = {0, 1, 0, 1};
        IDXGISwapChain_GetBuffer(sc, 0, &IID_ID3D11Texture2D, (void **)&bb); ID3D11Device_CreateRenderTargetView(d11, (ID3D11Resource *)bb, NULL, &rtv);
        for (i = 0; i < 240; i++) { ID3D11DeviceContext_ClearRenderTargetView(ctx, rtv, green); hr = IDXGISwapChain_Present(sc, 1, 0); Sleep(16); pump(); }
        SAY("d3d11 present", hr); }
    if (FAILED(D3D12CreateDevice(NULL, D3D_FEATURE_LEVEL_11_0, &IID_ID3D12Device, (void **)&d12))) return 1;
    ID3D12Device_CreateCommandQueue(d12, &qd, &IID_ID3D12CommandQueue, (void **)&q);
    hr = CreateDXGIFactory1(&IID_IDXGIFactory4, (void **)&f);
    SAY("dxgi factory", hr);
    hr = IDXGIFactory4_CreateSwapChain(f, (IUnknown *)q, &sd, &sc12);
    SAY("d3d12 swap chain", hr);
    if (SUCCEEDED(hr)) { draw12(d12, q, (IDXGISwapChain3 *)sc12); }
    printf("done\n");
    return 0;
}
