// Aster display lock: loaded into a game (never one with anti-cheat; see display_lock.rs) so that the
// game cannot change the TV's mode. Andrea, 17 Dec: Assassin's Creed Syndicate switched the TV to
// 1280x1024, then 4096x2160, then back, fourteen times, and minimized itself on each switch.
//
// The idea comes from gamescope's WSI layer: the game is told that the only resolution the screen
// has is the desktop's one, and a request to change the mode is answered "done" without touching
// the screen. Exclusive full screen at the desktop's own size changes nothing on the TV, and Aster's
// compositor keeps the window filling it.
//
// What is changed, and only for this process:
// - IDXGIOutput::GetDisplayModeList / GetDisplayModeList1 list only the desktop's size;
// - IDXGIOutput::FindClosestMatchingMode / 1 look for the closest mode at the desktop's size;
// - ChangeDisplaySettings(Ex)A/W, as imported by the game's modules, accept a different size
//   without applying it;
// - IDXGISwapChain::SetFullscreenState(TRUE) and swap chains created in full screen stay in a window while
//   GetFullscreenState answers TRUE, and ResizeTarget is left to the compositor (Direct3D 10/11 swap chains).
// If anything is missing or fails, the game is left exactly as it was.
#define WIN32_LEAN_AND_MEAN
#include <windows.h>
#include <initguid.h>
#include <dxgi.h>
#include <dxgi1_2.h>
#include <psapi.h>
#include <string.h>

typedef HRESULT (STDMETHODCALLTYPE *ListFn)(void *, DXGI_FORMAT, UINT, UINT *, DXGI_MODE_DESC *);
typedef HRESULT (STDMETHODCALLTYPE *List1Fn)(void *, DXGI_FORMAT, UINT, UINT *, DXGI_MODE_DESC1 *);
typedef HRESULT (STDMETHODCALLTYPE *ClosestFn)(void *, const DXGI_MODE_DESC *, DXGI_MODE_DESC *, IUnknown *);
typedef HRESULT (STDMETHODCALLTYPE *Closest1Fn)(void *, const DXGI_MODE_DESC1 *, DXGI_MODE_DESC1 *, IUnknown *);
typedef LONG (WINAPI *CdsExW)(LPCWSTR, DEVMODEW *, HWND, DWORD, LPVOID);
typedef LONG (WINAPI *CdsExA)(LPCSTR, DEVMODEA *, HWND, DWORD, LPVOID);
typedef LONG (WINAPI *CdsW)(DEVMODEW *, DWORD);
typedef LONG (WINAPI *CdsA)(DEVMODEA *, DWORD);
typedef HRESULT (WINAPI *CreateFactory1)(REFIID, void **);

static UINT desk_w, desk_h;
static ListFn real_list;
static List1Fn real_list1;
static ClosestFn real_closest;
static Closest1Fn real_closest1;
static CdsExW real_cds_ex_w;
static CdsExA real_cds_ex_a;
static CdsW real_cds_w;
static CdsA real_cds_a;

static int desktop_size(UINT w, UINT h) { return w == desk_w && h == desk_h; }
static void hook_swap_chain(IDXGIFactory1 *factory);

// Vtable slots (IUnknown 0-2, IDXGIObject 3-6, IDXGIOutput 7-18, IDXGIOutput1 19-22).
enum { SLOT_LIST = 8, SLOT_CLOSEST = 9, SLOT_LIST1 = 19, SLOT_CLOSEST1 = 20 };

static HRESULT STDMETHODCALLTYPE hook_list(void *self, DXGI_FORMAT format, UINT flags, UINT *count, DXGI_MODE_DESC *out) {
    UINT all = 0;
    HRESULT hr = real_list(self, format, flags, &all, NULL);
    if (FAILED(hr) || !count || all == 0) return real_list(self, format, flags, count, out);
    DXGI_MODE_DESC *modes = (DXGI_MODE_DESC *)HeapAlloc(GetProcessHeap(), 0, sizeof(DXGI_MODE_DESC) * all);
    if (!modes) return real_list(self, format, flags, count, out);
    hr = real_list(self, format, flags, &all, modes);
    UINT kept = 0;
    if (SUCCEEDED(hr)) for (UINT i = 0; i < all; i++) if (desktop_size(modes[i].Width, modes[i].Height)) modes[kept++] = modes[i];
    if (FAILED(hr) || kept == 0) { HeapFree(GetProcessHeap(), 0, modes); return real_list(self, format, flags, count, out); }
    if (!out) { *count = kept; HeapFree(GetProcessHeap(), 0, modes); return S_OK; }
    UINT room = *count < kept ? *count : kept;
    memcpy(out, modes, sizeof(DXGI_MODE_DESC) * room);
    *count = room;
    HeapFree(GetProcessHeap(), 0, modes);
    return room < kept ? DXGI_ERROR_MORE_DATA : S_OK;
}

static HRESULT STDMETHODCALLTYPE hook_list1(void *self, DXGI_FORMAT format, UINT flags, UINT *count, DXGI_MODE_DESC1 *out) {
    UINT all = 0;
    HRESULT hr = real_list1(self, format, flags, &all, NULL);
    if (FAILED(hr) || !count || all == 0) return real_list1(self, format, flags, count, out);
    DXGI_MODE_DESC1 *modes = (DXGI_MODE_DESC1 *)HeapAlloc(GetProcessHeap(), 0, sizeof(DXGI_MODE_DESC1) * all);
    if (!modes) return real_list1(self, format, flags, count, out);
    hr = real_list1(self, format, flags, &all, modes);
    UINT kept = 0;
    if (SUCCEEDED(hr)) for (UINT i = 0; i < all; i++) if (desktop_size(modes[i].Width, modes[i].Height)) modes[kept++] = modes[i];
    if (FAILED(hr) || kept == 0) { HeapFree(GetProcessHeap(), 0, modes); return real_list1(self, format, flags, count, out); }
    if (!out) { *count = kept; HeapFree(GetProcessHeap(), 0, modes); return S_OK; }
    UINT room = *count < kept ? *count : kept;
    memcpy(out, modes, sizeof(DXGI_MODE_DESC1) * room);
    *count = room;
    HeapFree(GetProcessHeap(), 0, modes);
    return room < kept ? DXGI_ERROR_MORE_DATA : S_OK;
}

static HRESULT STDMETHODCALLTYPE hook_closest(void *self, const DXGI_MODE_DESC *want, DXGI_MODE_DESC *found, IUnknown *device) {
    if (!want) return real_closest(self, want, found, device);
    DXGI_MODE_DESC mode = *want;
    if (mode.Width || mode.Height) { mode.Width = desk_w; mode.Height = desk_h; }
    return real_closest(self, &mode, found, device);
}

static HRESULT STDMETHODCALLTYPE hook_closest1(void *self, const DXGI_MODE_DESC1 *want, DXGI_MODE_DESC1 *found, IUnknown *device) {
    if (!want) return real_closest1(self, want, found, device);
    DXGI_MODE_DESC1 mode = *want;
    if (mode.Width || mode.Height) { mode.Width = desk_w; mode.Height = desk_h; }
    return real_closest1(self, &mode, found, device);
}

// A size other than the desktop's is accepted and not applied; anything else goes through.
static int foreign_size(DWORD fields, DWORD w, DWORD h) {
    return (fields & (DM_PELSWIDTH | DM_PELSHEIGHT)) && !desktop_size(w, h);
}
static LONG WINAPI hook_cds_ex_w(LPCWSTR name, DEVMODEW *mode, HWND hwnd, DWORD flags, LPVOID param) {
    if (mode && foreign_size(mode->dmFields, mode->dmPelsWidth, mode->dmPelsHeight)) return DISP_CHANGE_SUCCESSFUL;
    return real_cds_ex_w(name, mode, hwnd, flags, param);
}
static LONG WINAPI hook_cds_ex_a(LPCSTR name, DEVMODEA *mode, HWND hwnd, DWORD flags, LPVOID param) {
    if (mode && foreign_size(mode->dmFields, mode->dmPelsWidth, mode->dmPelsHeight)) return DISP_CHANGE_SUCCESSFUL;
    return real_cds_ex_a(name, mode, hwnd, flags, param);
}
static LONG WINAPI hook_cds_w(DEVMODEW *mode, DWORD flags) {
    if (mode && foreign_size(mode->dmFields, mode->dmPelsWidth, mode->dmPelsHeight)) return DISP_CHANGE_SUCCESSFUL;
    return real_cds_w(mode, flags);
}
static LONG WINAPI hook_cds_a(DEVMODEA *mode, DWORD flags) {
    if (mode && foreign_size(mode->dmFields, mode->dmPelsWidth, mode->dmPelsHeight)) return DISP_CHANGE_SUCCESSFUL;
    return real_cds_a(mode, flags);
}

static void *swap_slot(void **slot, void *hook) {
    DWORD old;
    if (!VirtualProtect(slot, sizeof(void *), PAGE_READWRITE, &old)) return NULL;
    void *previous = *slot;
    if (previous != hook) *slot = hook;
    VirtualProtect(slot, sizeof(void *), old, &old);
    return previous == hook ? NULL : previous;
}

static void hook_dxgi(void) {
    HMODULE dxgi = LoadLibraryW(L"dxgi.dll");
    CreateFactory1 create = dxgi ? (CreateFactory1)(void *)GetProcAddress(dxgi, "CreateDXGIFactory1") : NULL;
    IDXGIFactory1 *factory = NULL;
    if (!create || FAILED(create(&IID_IDXGIFactory1, (void **)&factory))) return;
    IDXGIAdapter1 *adapter = NULL;
    IDXGIOutput *output = NULL;
    for (UINT a = 0; !output && SUCCEEDED(factory->lpVtbl->EnumAdapters1(factory, a, &adapter)); a++) {
        adapter->lpVtbl->EnumOutputs(adapter, 0, &output);
        adapter->lpVtbl->Release(adapter);
    }
    if (output) {
        void **vtbl = *(void ***)output;
        real_list = (ListFn)swap_slot(&vtbl[SLOT_LIST], (void *)hook_list);
        real_closest = (ClosestFn)swap_slot(&vtbl[SLOT_CLOSEST], (void *)hook_closest);
        IDXGIOutput1 *output1 = NULL;
        if (SUCCEEDED(output->lpVtbl->QueryInterface(output, &IID_IDXGIOutput1, (void **)&output1))) {
            void **vtbl1 = *(void ***)output1;
            real_list1 = (List1Fn)swap_slot(&vtbl1[SLOT_LIST1], (void *)hook_list1);
            real_closest1 = (Closest1Fn)swap_slot(&vtbl1[SLOT_CLOSEST1], (void *)hook_closest1);
            output1->lpVtbl->Release(output1);
        }
        // The output object is kept: its class's vtable must stay loaded for the game's lifetime.
    }
    hook_swap_chain(factory);
    // Kept, like the output: the factory's class must stay loaded with its hooked methods.
}

// Replace one import of `module`, if it imports it, and return the function it called before.
static void *patch_import(HMODULE module, const char *dll, const char *name, void *hook) {
    BYTE *base = (BYTE *)module;
    IMAGE_DOS_HEADER *dos = (IMAGE_DOS_HEADER *)base;
    if (dos->e_magic != IMAGE_DOS_SIGNATURE) return NULL;
    IMAGE_NT_HEADERS *nt = (IMAGE_NT_HEADERS *)(base + dos->e_lfanew);
    IMAGE_DATA_DIRECTORY dir = nt->OptionalHeader.DataDirectory[IMAGE_DIRECTORY_ENTRY_IMPORT];
    if (!dir.VirtualAddress) return NULL;
    for (IMAGE_IMPORT_DESCRIPTOR *imp = (IMAGE_IMPORT_DESCRIPTOR *)(base + dir.VirtualAddress); imp->Name; imp++) {
        if (_stricmp((const char *)(base + imp->Name), dll) != 0 || !imp->OriginalFirstThunk) continue;
        IMAGE_THUNK_DATA *names = (IMAGE_THUNK_DATA *)(base + imp->OriginalFirstThunk);
        IMAGE_THUNK_DATA *slots = (IMAGE_THUNK_DATA *)(base + imp->FirstThunk);
        for (; names->u1.AddressOfData; names++, slots++) {
            if (IMAGE_SNAP_BY_ORDINAL(names->u1.Ordinal)) continue;
            IMAGE_IMPORT_BY_NAME *by = (IMAGE_IMPORT_BY_NAME *)(base + names->u1.AddressOfData);
            if (strcmp((const char *)by->Name, name) == 0) return swap_slot((void **)&slots->u1.Function, hook);
        }
    }
    return NULL;
}

static void hook_imports(void) {
    HMODULE modules[1024];
    DWORD bytes = 0;
    if (!K32EnumProcessModules(GetCurrentProcess(), modules, sizeof(modules), &bytes)) return;
    HMODULE self = NULL;
    GetModuleHandleExW(GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS | GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT, (LPCWSTR)(void *)hook_imports, &self);
    HMODULE user32 = GetModuleHandleW(L"user32.dll");
    for (DWORD i = 0; i < bytes / sizeof(HMODULE); i++) {
        if (modules[i] == self || modules[i] == user32) continue;
        void *p;
        if ((p = patch_import(modules[i], "user32.dll", "ChangeDisplaySettingsExW", (void *)hook_cds_ex_w)) && !real_cds_ex_w) real_cds_ex_w = (CdsExW)p;
        if ((p = patch_import(modules[i], "user32.dll", "ChangeDisplaySettingsExA", (void *)hook_cds_ex_a)) && !real_cds_ex_a) real_cds_ex_a = (CdsExA)p;
        if ((p = patch_import(modules[i], "user32.dll", "ChangeDisplaySettingsW", (void *)hook_cds_w)) && !real_cds_w) real_cds_w = (CdsW)p;
        if ((p = patch_import(modules[i], "user32.dll", "ChangeDisplaySettingsA", (void *)hook_cds_a)) && !real_cds_a) real_cds_a = (CdsA)p;
    }
}

// --- Exclusive full screen, as gamescope does it: the game believes it is in exclusive full screen,
// DXGI keeps it in a window, and the TV keeps its mode. Andrea's second test of Syndicate: with the
// mode list locked the TV still went to 4096x2160, because the game had read its list 13 s before the
// lock arrived and re-enters exclusive full screen with that mode at every focus change.
typedef HRESULT (STDMETHODCALLTYPE *SetFsFn)(void *, BOOL, IDXGIOutput *);
typedef HRESULT (STDMETHODCALLTYPE *GetFsFn)(void *, BOOL *, IDXGIOutput **);
typedef HRESULT (STDMETHODCALLTYPE *ResizeTargetFn)(void *, const DXGI_MODE_DESC *);
typedef HRESULT (STDMETHODCALLTYPE *ContainingFn)(void *, IDXGIOutput **);
typedef HRESULT (STDMETHODCALLTYPE *CreateChainFn)(void *, IUnknown *, DXGI_SWAP_CHAIN_DESC *, IDXGISwapChain **);
typedef HRESULT (STDMETHODCALLTYPE *CreateForHwndFn)(void *, IUnknown *, HWND, const DXGI_SWAP_CHAIN_DESC1 *,
    const DXGI_SWAP_CHAIN_FULLSCREEN_DESC *, IDXGIOutput *, IDXGISwapChain1 **);
typedef HRESULT (WINAPI *D3D11CreateDeviceFn)(IDXGIAdapter *, int, HMODULE, UINT, const int *, UINT, UINT, IUnknown **, int *, IUnknown **);

// IDXGISwapChain: 8 Present, 9 GetBuffer, 10 SetFullscreenState, 11 GetFullscreenState, 12 GetDesc,
// 13 ResizeBuffers, 14 ResizeTarget, 15 GetContainingOutput. IDXGIFactory: 10 CreateSwapChain;
// IDXGIFactory2: 15 CreateSwapChainForHwnd.
enum { SLOT_SET_FS = 10, SLOT_GET_FS = 11, SLOT_RESIZE_TARGET = 14, SLOT_CONTAINING = 15,
       SLOT_CREATE_CHAIN = 10, SLOT_CREATE_FOR_HWND = 15 };

static SetFsFn real_set_fs;
static GetFsFn real_get_fs;
static ResizeTargetFn real_resize_target;
static ContainingFn real_containing;
static CreateChainFn real_create_chain;
static CreateForHwndFn real_create_for_hwnd;

static SRWLOCK fake_lock = SRWLOCK_INIT;
static void *fake_chains[32];

static int is_fake(void *chain) {
    int found = 0;
    AcquireSRWLockShared(&fake_lock);
    for (int i = 0; i < 32 && !found; i++) found = fake_chains[i] == chain;
    ReleaseSRWLockShared(&fake_lock);
    return found;
}

static void set_fake(void *chain, int on) {
    AcquireSRWLockExclusive(&fake_lock);
    int slot = -1;
    for (int i = 0; i < 32; i++) {
        if (fake_chains[i] == chain) { if (!on) fake_chains[i] = NULL; slot = -2; break; }
        if (!fake_chains[i] && slot == -1) slot = i;
    }
    if (on && slot >= 0) fake_chains[slot] = chain;
    ReleaseSRWLockExclusive(&fake_lock);
}

static HRESULT STDMETHODCALLTYPE hook_set_fs(void *self, BOOL fullscreen, IDXGIOutput *target) {
    // Leaving exclusive full screen also undoes one the game entered before the lock arrived.
    HRESULT hr = real_set_fs(self, FALSE, NULL);
    if (SUCCEEDED(hr)) set_fake(self, fullscreen ? 1 : 0);
    (void)target;
    return hr;
}

static HRESULT STDMETHODCALLTYPE hook_get_fs(void *self, BOOL *fullscreen, IDXGIOutput **target) {
    HRESULT hr = real_get_fs(self, fullscreen, target);
    if (SUCCEEDED(hr) && is_fake(self)) {
        if (fullscreen) *fullscreen = TRUE;
        if (target && !*target && real_containing) real_containing(self, target);
    }
    return hr;
}

static HRESULT STDMETHODCALLTYPE hook_resize_target(void *self, const DXGI_MODE_DESC *mode) {
    // In the pretended full screen the window already belongs to Aster's compositor.
    if (is_fake(self)) return S_OK;
    return real_resize_target(self, mode);
}

static HRESULT STDMETHODCALLTYPE hook_create_chain(void *self, IUnknown *device, DXGI_SWAP_CHAIN_DESC *desc, IDXGISwapChain **chain) {
    if (!desc || desc->Windowed) return real_create_chain(self, device, desc, chain);
    DXGI_SWAP_CHAIN_DESC windowed = *desc;
    windowed.Windowed = TRUE;
    HRESULT hr = real_create_chain(self, device, &windowed, chain);
    if (SUCCEEDED(hr) && chain && *chain) set_fake(*chain, 1);
    return hr;
}

static HRESULT STDMETHODCALLTYPE hook_create_for_hwnd(void *self, IUnknown *device, HWND hwnd, const DXGI_SWAP_CHAIN_DESC1 *desc,
    const DXGI_SWAP_CHAIN_FULLSCREEN_DESC *full, IDXGIOutput *output, IDXGISwapChain1 **chain) {
    if (!full || full->Windowed) return real_create_for_hwnd(self, device, hwnd, desc, full, output, chain);
    DXGI_SWAP_CHAIN_FULLSCREEN_DESC windowed = *full;
    windowed.Windowed = TRUE;
    HRESULT hr = real_create_for_hwnd(self, device, hwnd, desc, &windowed, output, chain);
    if (SUCCEEDED(hr) && chain && *chain) set_fake(*chain, 1);
    return hr;
}

// A throwaway Direct3D 11 swap chain on a hidden window, only to reach the swap chain's methods.
static void hook_swap_chain(IDXGIFactory1 *factory) {
    HMODULE d3d11 = LoadLibraryW(L"d3d11.dll");
    D3D11CreateDeviceFn create = d3d11 ? (D3D11CreateDeviceFn)(void *)GetProcAddress(d3d11, "D3D11CreateDevice") : NULL;
    if (!create) return;
    IUnknown *device = NULL;
    if (FAILED(create(NULL, 1 /* hardware */, NULL, 0, NULL, 0, 7 /* SDK */, &device, NULL, NULL)) || !device) return;
    HWND window = CreateWindowExW(0, L"STATIC", L"", WS_POPUP, 0, 0, 64, 64, NULL, NULL, NULL, NULL);
    if (window) {
        DXGI_SWAP_CHAIN_DESC desc;
        ZeroMemory(&desc, sizeof(desc));
        desc.BufferDesc.Width = 64;
        desc.BufferDesc.Height = 64;
        desc.BufferDesc.Format = DXGI_FORMAT_R8G8B8A8_UNORM;
        desc.SampleDesc.Count = 1;
        desc.BufferUsage = DXGI_USAGE_RENDER_TARGET_OUTPUT;
        desc.BufferCount = 1;
        desc.OutputWindow = window;
        desc.Windowed = TRUE;
        IDXGISwapChain *chain = NULL;
        if (SUCCEEDED(factory->lpVtbl->CreateSwapChain(factory, device, &desc, &chain)) && chain) {
            void **vtbl = *(void ***)chain;
            real_containing = (ContainingFn)vtbl[SLOT_CONTAINING];
            real_set_fs = (SetFsFn)swap_slot(&vtbl[SLOT_SET_FS], (void *)hook_set_fs);
            real_get_fs = (GetFsFn)swap_slot(&vtbl[SLOT_GET_FS], (void *)hook_get_fs);
            real_resize_target = (ResizeTargetFn)swap_slot(&vtbl[SLOT_RESIZE_TARGET], (void *)hook_resize_target);
            chain->lpVtbl->Release(chain);
        }
        DestroyWindow(window);
    }
    device->lpVtbl->Release(device);
    // Swap chains created from now on start windowed.
    void **fvtbl = *(void ***)factory;
    real_create_chain = (CreateChainFn)swap_slot(&fvtbl[SLOT_CREATE_CHAIN], (void *)hook_create_chain);
    IDXGIFactory2 *factory2 = NULL;
    if (SUCCEEDED(factory->lpVtbl->QueryInterface(factory, &IID_IDXGIFactory2, (void **)&factory2))) {
        void **f2 = *(void ***)factory2;
        real_create_for_hwnd = (CreateForHwndFn)swap_slot(&f2[SLOT_CREATE_FOR_HWND], (void *)hook_create_for_hwnd);
        factory2->lpVtbl->Release(factory2);
    }
}

static DWORD WINAPI install(LPVOID unused) {
    (void)unused;
    // The mode saved for the desktop, not the current one: the game may already have changed it.
    DEVMODEW mode;
    ZeroMemory(&mode, sizeof(mode));
    mode.dmSize = sizeof(mode);
    if (!EnumDisplaySettingsW(NULL, ENUM_REGISTRY_SETTINGS, &mode) || !mode.dmPelsWidth || !mode.dmPelsHeight) return 0;
    desk_w = mode.dmPelsWidth;
    desk_h = mode.dmPelsHeight;
    // Unhooked functions still need a target before their hook can be reached.
    HMODULE user32 = GetModuleHandleW(L"user32.dll");
    if (user32) {
        real_cds_ex_w = (CdsExW)(void *)GetProcAddress(user32, "ChangeDisplaySettingsExW");
        real_cds_ex_a = (CdsExA)(void *)GetProcAddress(user32, "ChangeDisplaySettingsExA");
        real_cds_w = (CdsW)(void *)GetProcAddress(user32, "ChangeDisplaySettingsW");
        real_cds_a = (CdsA)(void *)GetProcAddress(user32, "ChangeDisplaySettingsA");
    }
    hook_imports();
    hook_dxgi();
    return 1;
}

BOOL WINAPI DllMain(HINSTANCE instance, DWORD reason, LPVOID reserved) {
    (void)reserved;
    if (reason == DLL_PROCESS_ATTACH) {
        DisableThreadLibraryCalls(instance);
        HANDLE thread = CreateThread(NULL, 0, install, NULL, 0, NULL);
        if (thread) CloseHandle(thread);
    }
    return TRUE;
}
