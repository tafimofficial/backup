package com.televault.app;

import android.Manifest;
import android.annotation.SuppressLint;
import android.app.Activity;
import android.graphics.Color;
import android.os.Build;
import android.os.Bundle;
import android.view.View;
import android.view.ViewGroup;
import android.webkit.WebChromeClient;
import android.webkit.WebSettings;
import android.webkit.WebView;
import android.webkit.WebViewClient;
import android.widget.FrameLayout;

import java.util.ArrayList;
import java.util.List;

public class MainActivity extends Activity {
    private static final int REQ_PERMS = 2001;
    private WebView webView;
    private FrameLayout rootLayout;
    private View customVideoView;
    private WebChromeClient chromeClient;
    private WebChromeClient.CustomViewCallback customViewCallback;

    @SuppressLint("SetJavaScriptEnabled")
    @Override
    protected void onCreate(Bundle savedInstanceState) {
        super.onCreate(savedInstanceState);

        rootLayout = new FrameLayout(this);
        rootLayout.setBackgroundColor(Color.parseColor("#0A0E17"));
        setContentView(rootLayout);

        webView = new WebView(this);
        webView.setBackgroundColor(Color.parseColor("#0A0E17"));
        WebSettings ws = webView.getSettings();
        ws.setJavaScriptEnabled(true);
        ws.setDomStorageEnabled(true);
        ws.setMediaPlaybackRequiresUserGesture(false);
        ws.setAllowFileAccess(false);
        ws.setBuiltInZoomControls(false);
        ws.setDisplayZoomControls(false);
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.LOLLIPOP) {
            ws.setMixedContentMode(WebSettings.MIXED_CONTENT_COMPATIBILITY_MODE);
        }

        webView.setWebViewClient(new WebViewClient());
        chromeClient = new WebChromeClient() {
            @Override
            public boolean onConsoleMessage(android.webkit.ConsoleMessage cm) {
                android.util.Log.d("TeleVaultJS", cm.message() + " (" + cm.sourceId() + ":" + cm.lineNumber() + ")");
                return super.onConsoleMessage(cm);
            }

            @Override
            public void onShowCustomView(View view, CustomViewCallback callback) {
                if (customVideoView != null) {
                    onHideCustomView();
                    return;
                }
                customVideoView = view;
                customViewCallback = callback;
                rootLayout.addView(view, new FrameLayout.LayoutParams(
                        ViewGroup.LayoutParams.MATCH_PARENT,
                        ViewGroup.LayoutParams.MATCH_PARENT));
                webView.setVisibility(View.GONE);
            }

            @Override
            public void onHideCustomView() {
                if (customVideoView == null) return;
                rootLayout.removeView(customVideoView);
                customVideoView = null;
                if (customViewCallback != null) {
                    customViewCallback.onCustomViewHidden();
                    customViewCallback = null;
                }
                webView.setVisibility(View.VISIBLE);
            }
        };
        webView.setWebChromeClient(chromeClient);

        rootLayout.addView(webView, new FrameLayout.LayoutParams(
                ViewGroup.LayoutParams.MATCH_PARENT,
                ViewGroup.LayoutParams.MATCH_PARENT));

        requestAppPermissions();

        new Thread(() -> {
            int port = NativeBridge.ensureInitialized(getApplicationContext());
            NativeBridge.attachActivity(MainActivity.this);
            runOnUiThread(() -> {
                if (!isFinishing() && port > 0) {
                    webView.loadUrl("http://127.0.0.1:" + port + "/");
                }
            });
        }).start();
    }

    public void requestAppPermissions() {
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.M) return;
        List<String> needed = new ArrayList<>();
        if (Build.VERSION.SDK_INT >= 33) {
            needed.add(Manifest.permission.READ_MEDIA_IMAGES);
            needed.add(Manifest.permission.READ_MEDIA_VIDEO);
        } else {
            needed.add(Manifest.permission.READ_EXTERNAL_STORAGE);
            if (Build.VERSION.SDK_INT <= 28) {
                needed.add(Manifest.permission.WRITE_EXTERNAL_STORAGE);
            }
        }
        List<String> toAsk = new ArrayList<>();
        for (String p : needed) {
            if (checkSelfPermission(p) != android.content.pm.PackageManager.PERMISSION_GRANTED) {
                toAsk.add(p);
            }
        }
        if (!toAsk.isEmpty()) {
            requestPermissions(toAsk.toArray(new String[0]), REQ_PERMS);
        }
    }

    @Override
    public void onRequestPermissionsResult(int requestCode, String[] permissions, int[] grantResults) {
        super.onRequestPermissionsResult(requestCode, permissions, grantResults);
        if (requestCode == REQ_PERMS) {
            NativeBridge.nativeTriggerBackupScan();
            if (webView != null) {
                webView.evaluateJavascript("window.dispatchEvent(new Event('tv-perms-updated'))", null);
            }
        }
    }

    @Override
    protected void onPause() {
        super.onPause();
        NativeBridge.nativeFlush();
    }

    @Override
    protected void onStop() {
        super.onStop();
        NativeBridge.nativeFlush();
    }

    @Override
    protected void onDestroy() {
        NativeBridge.nativeFlush();
        super.onDestroy();
    }

    @Override
    protected void onResume() {
        super.onResume();
        NativeBridge.attachActivity(this);
    }

    @Override
    public void onBackPressed() {
        if (customVideoView != null && chromeClient != null) {
            chromeClient.onHideCustomView();
            return;
        }
        if (webView != null) {
            webView.evaluateJavascript(
                    "(function(){var lb=document.getElementById('lightbox');if(lb&&!lb.classList.contains('hidden')){document.getElementById('lb-close').click();return 'handled';}" +
                    "var m=document.getElementById('modal-backdrop');if(m&&!m.classList.contains('hidden')){document.getElementById('modal-close').click();return 'handled';}return '';})()",
                    val -> {
                        if (val == null || !val.contains("handled")) {
                            MainActivity.super.onBackPressed();
                        }
                    }
            );
            return;
        }
        super.onBackPressed();
    }
}
