// Optional Windows test harness. The dynamic WFP session lasts only for this run.
#include <winsock2.h>
#include <windows.h>
#include <initguid.h>
#include <fwpmu.h>
#include <process.h>
#include <stdio.h>

#pragma comment(lib, "fwpuclnt.lib")

int wmain(int argc, wchar_t **argv) {
    if (argc < 2 || argc > 3) {
        fputs("usage: offline FILE.wav [STOP_MS]\n", stderr);
        return 2;
    }
    wchar_t exe[MAX_PATH];
    DWORD length = GetFullPathNameW(L"target\\x86_64-pc-windows-msvc\\release\\asr-wav.exe",
                                    MAX_PATH, exe, NULL);
    if (!length || length >= MAX_PATH) return 2;
    HANDLE engine = NULL;
    FWPM_SESSION0 session = {0};
    session.flags = FWPM_SESSION_FLAG_DYNAMIC;
    DWORD error = FwpmEngineOpen0(NULL, RPC_C_AUTHN_WINNT, NULL, &session, &engine);
    FWP_BYTE_BLOB *app = NULL;
    if (!error) error = FwpmGetAppIdFromFileName0(exe, &app);
    const GUID *layers[] = {
        &FWPM_LAYER_ALE_AUTH_CONNECT_V4, &FWPM_LAYER_ALE_AUTH_CONNECT_V6,
        &FWPM_LAYER_ALE_AUTH_RECV_ACCEPT_V4, &FWPM_LAYER_ALE_AUTH_RECV_ACCEPT_V6
    };
    FWPM_FILTER_CONDITION0 condition = {0};
    condition.fieldKey = FWPM_CONDITION_ALE_APP_ID;
    condition.matchType = FWP_MATCH_EQUAL;
    condition.conditionValue.type = FWP_BYTE_BLOB_TYPE;
    condition.conditionValue.byteBlob = app;
    for (int i = 0; !error && i < 4; ++i) {
        FWPM_FILTER0 filter = {0};
        filter.displayData.name = L"KskVoiceType offline WAV test";
        filter.layerKey = *layers[i];
        filter.subLayerKey = FWPM_SUBLAYER_UNIVERSAL;
        filter.action.type = FWP_ACTION_BLOCK;
        filter.flags = FWPM_FILTER_FLAG_CLEAR_ACTION_RIGHT;
        filter.filterCondition = &condition;
        filter.numFilterConditions = 1;
        error = FwpmFilterAdd0(engine, &filter, NULL, NULL);
    }
    int result = 1;
    if (error) {
        fprintf(stderr, "WFP setup failed: 0x%08lx\n", error);
    } else {
        puts("WFP: IPv4 and IPv6 blocked for asr-wav.exe");
        fflush(stdout);
        // Quote the WAV path for the Windows CRT argument decoder.
        wchar_t quoted[MAX_PATH + 2];
        if (swprintf_s(quoted, MAX_PATH + 2, L"\"%ls\"", argv[1]) > 0)
            result = (int)_wspawnl(_P_WAIT, exe, L"asr-wav", quoted, argv[2], (wchar_t *)NULL);
    }
    if (app) FwpmFreeMemory0((void **)&app);
    if (engine) FwpmEngineClose0(engine);
    return result;
}
