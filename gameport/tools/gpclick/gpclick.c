/* gpclick: press a button in a window, from inside Wine.
 *
 *   gpclick.exe "<window title>" "<button text>" [timeout] [pick]
 *   gpclick.exe "<window title>" --list [timeout]
 *
 * [pick] selects the first drop-down item containing that text (e.g.
 * "WINDOWED" or "1024 x 768") before clicking. --list prints every
 * drop-down item, one per line, on stdout.
 *
 * Waits (default 30 s) for a top-level window whose title matches, then
 * clicks the child button with that caption. Used by GamePort to get past
 * launcher dialogs that appear on every start. Built without a C runtime.
 */
/* Minimal Win32 declarations: no Windows SDK needed to build. */
typedef void *HWND;
typedef int BOOL;
typedef unsigned short WCHAR;
typedef const WCHAR *LPCWSTR;
typedef long long LPARAM;
typedef unsigned long long WPARAM;
typedef long long LRESULT;
typedef BOOL (__stdcall *WNDENUMPROC)(HWND, LPARAM);
#define CALLBACK __stdcall
#define WINAPI __declspec(dllimport) __stdcall
#define TRUE 1
#define FALSE 0
#define NULL ((void *)0)
#define BM_CLICK 0x00F5
WINAPI void ExitProcess(unsigned int);
WINAPI LPCWSTR GetCommandLineW(void);
WINAPI void Sleep(unsigned long);
WINAPI int lstrcmpiW(LPCWSTR, LPCWSTR);
WINAPI HWND FindWindowW(LPCWSTR, LPCWSTR);
WINAPI BOOL EnumChildWindows(HWND, WNDENUMPROC, LPARAM);
WINAPI int GetWindowTextW(HWND, WCHAR *, int);
WINAPI LRESULT SendMessageW(HWND, unsigned int, WPARAM, LPARAM);
WINAPI WCHAR **CommandLineToArgvW(LPCWSTR, int *);
WINAPI int GetClassNameW(HWND, WCHAR *, int);
WINAPI int GetDlgCtrlID(HWND);
WINAPI HWND GetParent(HWND);
WINAPI void *GetStdHandle(unsigned long);
WINAPI BOOL WriteFile(void *, const void *, unsigned long, unsigned long *, void *);
WINAPI int WideCharToMultiByte(unsigned int, unsigned long, LPCWSTR, int, char *, int,
                               const char *, BOOL *);
#define CB_GETCOUNT 0x0146
#define CB_GETLBTEXT 0x0148
#define CB_SETCURSEL 0x014E
#define CBN_SELCHANGE 1
#define WM_COMMAND 0x0111
#define STD_OUTPUT_HANDLE ((unsigned long)-11)

static const WCHAR *g_button;
static const WCHAR *g_pick;
static HWND g_found;
static int g_list, g_picked;

static WCHAR lower(WCHAR c) { return (c >= 'A' && c <= 'Z') ? c + 32 : c; }

static int contains(const WCHAR *hay, const WCHAR *needle)
{
    int i, j;
    for (i = 0; hay[i]; i++)
    {
        for (j = 0; needle[j] && lower(hay[i + j]) == lower(needle[j]); j++) ;
        if (!needle[j]) return 1;
    }
    return 0;
}

static void out_line(const WCHAR *w)
{
    char buf[600];
    unsigned long n;
    int len = WideCharToMultiByte(65001, 0, w, -1, buf, 598, 0, 0);
    if (len <= 0) return;
    buf[len - 1] = '\n';
    WriteFile(GetStdHandle(STD_OUTPUT_HANDLE), buf, len, &n, 0);
}

static BOOL CALLBACK walk_combos(HWND hwnd, LPARAM lp)
{
    WCHAR cls[64], item[512];
    long long count, i;
    (void)lp;
    if (!GetClassNameW(hwnd, cls, 64) || lstrcmpiW(cls, L"ComboBox")) return TRUE;
    count = SendMessageW(hwnd, CB_GETCOUNT, 0, 0);
    for (i = 0; i < count; i++)
    {
        item[0] = 0;
        SendMessageW(hwnd, CB_GETLBTEXT, (WPARAM)i, (LPARAM)item);
        if (g_list) out_line(item);
        else if (!g_picked && g_pick && contains(item, g_pick))
        {
            SendMessageW(hwnd, CB_SETCURSEL, (WPARAM)i, 0);
            SendMessageW(GetParent(hwnd), WM_COMMAND,
                         ((WPARAM)CBN_SELCHANGE << 16) | (GetDlgCtrlID(hwnd) & 0xFFFF),
                         (LPARAM)hwnd);
            g_picked = 1;
            return FALSE;
        }
    }
    return TRUE;
}

static BOOL CALLBACK find_button(HWND hwnd, LPARAM lp)
{
    WCHAR text[256];
    (void)lp;
    if (GetWindowTextW(hwnd, text, 256) && lstrcmpiW(text, g_button) == 0)
    {
        g_found = hwnd;
        return FALSE;
    }
    /* also accept "&OK" style captions */
    if (text[0] == '&' && lstrcmpiW(text + 1, g_button) == 0)
    {
        g_found = hwnd;
        return FALSE;
    }
    return TRUE;
}

void __stdcall mainCRTStartup(void)
{
    int argc = 0, i, timeout = 30;
    WCHAR **argv = CommandLineToArgvW(GetCommandLineW(), &argc);
    if (!argv || argc < 3) ExitProcess(2);
    g_button = argv[2];
    g_list = lstrcmpiW(argv[2], L"--list") == 0;
    if (argc > 4) g_pick = argv[4];
    if (argc > 3)
    {
        timeout = 0;
        for (i = 0; argv[3][i] >= '0' && argv[3][i] <= '9'; i++)
            timeout = timeout * 10 + (argv[3][i] - '0');
    }
    for (i = 0; i < timeout * 4; i++)
    {
        HWND top = FindWindowW(NULL, argv[1]);
        if (top && g_list)
        {
            Sleep(1500);
            EnumChildWindows(top, walk_combos, 0);
            ExitProcess(0);
        }
        if (top)
        {
            g_found = NULL;
            EnumChildWindows(top, find_button, 0);
            if (g_found)
            {
                Sleep(1500); /* let the dialog finish initialising */
                if (g_pick)
                {
                    EnumChildWindows(top, walk_combos, 0);
                    if (!g_picked) ExitProcess(3); /* asked-for item not found */
                    Sleep(300);
                }
                SendMessageW(g_found, BM_CLICK, 0, 0);
                ExitProcess(0);
            }
        }
        Sleep(250);
    }
    ExitProcess(1);
}
