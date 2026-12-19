#import <AppKit/AppKit.h>
#import <WebKit/WebKit.h>

static WKWebView *page;
static NSTextView *editor;

void *probe_view(int browser) {
    if (browser) {
        WKWebViewConfiguration *config = [[WKWebViewConfiguration alloc] init];
        config.websiteDataStore = WKWebsiteDataStore.nonPersistentDataStore;
        page = [[WKWebView alloc] initWithFrame:NSZeroRect configuration:config];
        [page loadHTMLString:@"<!doctype html><title>Helix fixture</title>"
              "<meta http-equiv='Content-Security-Policy' content=\"default-src 'none'\">"
              "<input value='Fixture' aria-label='WebKit text'>" baseURL:nil];
        return (__bridge void *)page;
    }
    editor = [[NSTextView alloc] initWithFrame:NSZeroRect];
    editor.accessibilityLabel = @"Composer";
    return (__bridge void *)editor;
}

int probe_type(void) {
    NSWindow *window = editor.window;
    printf("Window %d, same window %d, key %d, editor can focus %d, visible %d\n",
      !!window, window == page.window, window.isKeyWindow, editor.acceptsFirstResponder, window.isVisible);
    // Ask our own NSWindow for its tree. This activates the AccessKit adapter.
    (void)window.contentView.accessibilityChildren;
    if (!window || window != page.window || ![window makeFirstResponder:editor]) return 0;
    [editor insertText:@"Hello 🌀" replacementRange:NSMakeRange(NSNotFound, 0)];
    [editor setSelectedRange:NSMakeRange(0, 5)];
    [editor setMarkedText:@"Пр" selectedRange:NSMakeRange(2, 0)
         replacementRange:editor.selectedRange];
    if (!editor.hasMarkedText) return 0;
    [editor insertText:@"Привет" replacementRange:NSMakeRange(NSNotFound, 0)];
    if (editor.hasMarkedText) return 0;
    return [editor.string isEqualToString:@"Привет 🌀"];
}

static void examine(id node, int depth) {
    if (!node || depth > 8) return;
    NSString *role = [node respondsToSelector:@selector(accessibilityRole)] ? [node accessibilityRole] : nil;
    const char *name = node == editor ? " composer" : node == page ? " page" : "";
    printf("AX %*s%s%s\n", depth * 2, "", role.UTF8String ?: "-", name);
    if ([node respondsToSelector:@selector(accessibilityChildren)]) {
        for (id child in [node accessibilityChildren]) examine(child, depth + 1);
    }
}

int probe_check(void) {
    examine(editor.window, 0);
    NSWindow *window = editor.window;
    int pageOK = page.bounds.size.height > 0 && [page.title isEqualToString:@"Helix fixture"];
    int inputOK = editor.bounds.size.height > 0 && window.firstResponder == editor;
    int axOK = [editor.accessibilityRole isEqualToString:NSAccessibilityTextAreaRole]
        && [editor.accessibilityLabel isEqualToString:@"Composer"];
    printf("WebKit title and layout %d, editor focus and layout %d, editor AX %d\n",
           pageOK, inputOK, axOK);
    return pageOK && inputOK && axOK;
}

void probe_appkit(void) {
    @autoreleasepool {
        NSApplication *app = NSApplication.sharedApplication;
        [app setActivationPolicy:NSApplicationActivationPolicyRegular];
        NSWindow *window = [[NSWindow alloc]
            initWithContentRect:NSMakeRect(0, 0, 430, 430)
            styleMask:NSWindowStyleMaskTitled | NSWindowStyleMaskClosable
            backing:NSBackingStoreBuffered defer:NO];
        window.title = @"Helix AppKit check";
        [window center];
        probe_view(0);
        probe_view(1);
        editor.frame = NSMakeRect(0, 0, 430, 70);
        page.frame = NSMakeRect(0, 70, 430, 70);
        [window.contentView addSubview:editor];
        [window.contentView addSubview:page];
        [window makeKeyAndOrderFront:nil];
        [app activate];
        dispatch_after(dispatch_time(DISPATCH_TIME_NOW, 450 * NSEC_PER_MSEC), dispatch_get_main_queue(), ^{
            printf("Text replacement %d\n", probe_type());
        });
        dispatch_after(dispatch_time(DISPATCH_TIME_NOW, 1800 * NSEC_PER_MSEC), dispatch_get_main_queue(), ^{
            printf("Native check %d\n", probe_check());
            [app terminate:nil];
        });
        [app run];
    }
}
