// Hands and ears for a Mac that nobody sits at: moves the mouse, presses keys,
// and writes down what VoiceOver would be told. Only try.sh uses it.
//
//   clang -fobjc-arc -framework Cocoa -framework Carbon hands.m -o hands

#import <Carbon/Carbon.h>
#import <Cocoa/Cocoa.h>

static void say(NSString *text) {
	printf("%s\n", text.UTF8String);
	fflush(stdout);
}

static void fail(NSString *text) {
	fprintf(stderr, "%s\n", text.UTF8String);
	exit(1);
}

#pragma mark - A screen

// Macs without a screen have a small and blurred one. Apps for remote work add
// another one in this way, which is not documented.
@interface CGVirtualDisplayDescriptor : NSObject
- (void)setDispatchQueue:(dispatch_queue_t)queue;
@property(strong) NSString *name;
@property unsigned int maxPixelsWide;
@property unsigned int maxPixelsHigh;
@property unsigned int vendorID;
@property unsigned int productID;
@property unsigned int serialNum;
@property CGSize sizeInMillimeters;
@end

@interface CGVirtualDisplayMode : NSObject
- (instancetype)initWithWidth:(unsigned int)width
                       height:(unsigned int)height
                  refreshRate:(double)rate;
@end

@interface CGVirtualDisplaySettings : NSObject
@property unsigned int hiDPI;
@property(strong) NSArray *modes;
@end

@interface CGVirtualDisplay : NSObject
- (instancetype)initWithDescriptor:(CGVirtualDisplayDescriptor *)descriptor;
- (BOOL)applySettings:(CGVirtualDisplaySettings *)settings;
@property(readonly) CGDirectDisplayID displayID;
@end

static void listScreens(void) {
	CGDirectDisplayID all[16];
	uint32_t count = 0;
	CGGetOnlineDisplayList(16, all, &count);
	for (uint32_t i = 0; i < count; i++) {
		CGDisplayModeRef mode = CGDisplayCopyDisplayMode(all[i]);
		CGRect place = CGDisplayBounds(all[i]);
		say([NSString stringWithFormat:@"screen %u at %g, %g: %zu x %zu points, %zu x %zu pixels%@%@",
		                               all[i], place.origin.x, place.origin.y,
		                               CGDisplayModeGetWidth(mode), CGDisplayModeGetHeight(mode),
		                               CGDisplayModeGetPixelWidth(mode), CGDisplayModeGetPixelHeight(mode),
		                               CGDisplayIsMain(all[i]) ? @", main" : @"",
		                               CGDisplayIsInMirrorSet(all[i]) ? @", mirrored" : @""]);
		CGDisplayModeRelease(mode);
	}
}

static CGVirtualDisplay *screen;

static void showScreen(unsigned int width, unsigned int height) {
	CGVirtualDisplayDescriptor *descriptor = [NSClassFromString(@"CGVirtualDisplayDescriptor") new];
	if (!descriptor) fail(@"This version of macOS cannot add a screen");
	[descriptor setDispatchQueue:dispatch_get_main_queue()];
	descriptor.name = @"Pad";
	descriptor.maxPixelsWide = width * 2;
	descriptor.maxPixelsHigh = height * 2;
	descriptor.sizeInMillimeters = CGSizeMake(width * 0.2, height * 0.2);
	descriptor.vendorID = 0x7061;
	descriptor.productID = 0x0064;
	descriptor.serialNum = 1;
	screen = [[NSClassFromString(@"CGVirtualDisplay") alloc] initWithDescriptor:descriptor];
	CGVirtualDisplaySettings *settings = [NSClassFromString(@"CGVirtualDisplaySettings") new];
	settings.hiDPI = 1;
	settings.modes = @[ [[NSClassFromString(@"CGVirtualDisplayMode") alloc] initWithWidth:width
	                                                                               height:height
	                                                                          refreshRate:60] ];
	if (!screen || ![screen applySettings:settings]) fail(@"The screen could not be added");

	// The others show the same, so that everything is on this one.
	CGDirectDisplayID all[16];
	uint32_t count = 0;
	CGGetOnlineDisplayList(16, all, &count);
	CGDisplayConfigRef change;
	CGBeginDisplayConfiguration(&change);
	for (uint32_t i = 0; i < count; i++) {
		if (all[i] != screen.displayID) CGConfigureDisplayMirrorOfDisplay(change, all[i], screen.displayID);
	}
	CGError error = CGCompleteDisplayConfiguration(change, kCGConfigureForSession);
	if (error) fail([NSString stringWithFormat:@"The screens could not be arranged: %d", error]);
	listScreens();
	// It is there for as long as this runs.
	[[NSRunLoop mainRunLoop] run];
}

#pragma mark - The mouse and the keyboard

static void post(CGEventRef event) {
	CGEventPost(kCGHIDEventTap, event);
	CFRelease(event);
	usleep(30000);
}

static void mouse(CGEventType type, CGPoint place, CGMouseButton button, int64_t clicks) {
	CGEventRef event = CGEventCreateMouseEvent(NULL, type, place, button);
	CGEventSetIntegerValueField(event, kCGMouseEventClickState, clicks);
	post(event);
}

static void move(CGPoint to) {
	// Nothing notices a mouse that is suddenly somewhere else.
	mouse(kCGEventMouseMoved, CGPointMake(to.x + 3, to.y + 2), kCGMouseButtonLeft, 0);
	mouse(kCGEventMouseMoved, to, kCGMouseButtonLeft, 0);
}

static void click(CGPoint at, NSString *how) {
	move(at);
	if ([how isEqual:@"right"]) {
		mouse(kCGEventRightMouseDown, at, kCGMouseButtonRight, 1);
		mouse(kCGEventRightMouseUp, at, kCGMouseButtonRight, 1);
		return;
	}
	for (int64_t count = 1; count <= ([how isEqual:@"double"] ? 2 : 1); count++) {
		mouse(kCGEventLeftMouseDown, at, kCGMouseButtonLeft, count);
		mouse(kCGEventLeftMouseUp, at, kCGMouseButtonLeft, count);
	}
}

static void drag(CGPoint from, CGPoint to) {
	move(from);
	mouse(kCGEventLeftMouseDown, from, kCGMouseButtonLeft, 1);
	for (int step = 1; step <= 10; step++) {
		CGPoint at = CGPointMake(from.x + (to.x - from.x) * step / 10, from.y + (to.y - from.y) * step / 10);
		mouse(kCGEventLeftMouseDragged, at, kCGMouseButtonLeft, 1);
	}
	mouse(kCGEventLeftMouseUp, to, kCGMouseButtonLeft, 1);
}

/// Presses something like "cmd+shift+p".
static void press(NSString *keys) {
	NSDictionary *codes = @{
		@"a" : @(kVK_ANSI_A), @"b" : @(kVK_ANSI_B), @"c" : @(kVK_ANSI_C), @"d" : @(kVK_ANSI_D),
		@"e" : @(kVK_ANSI_E), @"f" : @(kVK_ANSI_F), @"g" : @(kVK_ANSI_G), @"h" : @(kVK_ANSI_H),
		@"i" : @(kVK_ANSI_I), @"j" : @(kVK_ANSI_J), @"k" : @(kVK_ANSI_K), @"l" : @(kVK_ANSI_L),
		@"m" : @(kVK_ANSI_M), @"n" : @(kVK_ANSI_N), @"o" : @(kVK_ANSI_O), @"p" : @(kVK_ANSI_P),
		@"q" : @(kVK_ANSI_Q), @"r" : @(kVK_ANSI_R), @"s" : @(kVK_ANSI_S), @"t" : @(kVK_ANSI_T),
		@"u" : @(kVK_ANSI_U), @"v" : @(kVK_ANSI_V), @"w" : @(kVK_ANSI_W), @"x" : @(kVK_ANSI_X),
		@"y" : @(kVK_ANSI_Y), @"z" : @(kVK_ANSI_Z), @"," : @(kVK_ANSI_Comma),
		@"\\" : @(kVK_ANSI_Backslash), @"return" : @(kVK_Return), @"tab" : @(kVK_Tab),
		@"space" : @(kVK_Space), @"escape" : @(kVK_Escape), @"left" : @(kVK_LeftArrow),
		@"right" : @(kVK_RightArrow), @"up" : @(kVK_UpArrow), @"down" : @(kVK_DownArrow),
		@"home" : @(kVK_Home), @"end" : @(kVK_End), @"f1" : @(kVK_F1), @"f5" : @(kVK_F5),
		@"f6" : @(kVK_F6), @"delete" : @(kVK_Delete),
	};
	NSDictionary *flags = @{
		@"cmd" : @(kCGEventFlagMaskCommand),
		@"shift" : @(kCGEventFlagMaskShift),
		@"alt" : @(kCGEventFlagMaskAlternate),
		@"ctrl" : @(kCGEventFlagMaskControl),
	};
	CGEventFlags held = 0;
	NSNumber *code = nil;
	for (NSString *part in [keys componentsSeparatedByString:@"+"]) {
		if (flags[part]) held |= [flags[part] unsignedLongLongValue];
		else code = codes[part];
	}
	if (!code) fail([NSString stringWithFormat:@"There is no key for %@", keys]);
	for (int down = 1; down >= 0; down--) {
		CGEventRef event = CGEventCreateKeyboardEvent(NULL, code.unsignedShortValue, down);
		CGEventSetFlags(event, held);
		post(event);
	}
}

static void type(NSString *text) {
	for (NSUInteger i = 0; i < text.length; i++) {
		unichar letter = [text characterAtIndex:i];
		for (int down = 1; down >= 0; down--) {
			CGEventRef event = CGEventCreateKeyboardEvent(NULL, 0, down);
			CGEventSetFlags(event, 0);
			CGEventKeyboardSetUnicodeString(event, 1, &letter);
			post(event);
		}
	}
}

#pragma mark - What VoiceOver is told

static id valueOf(AXUIElementRef element, CFStringRef name) {
	CFTypeRef value = NULL;
	AXUIElementCopyAttributeValue(element, name, &value);
	return CFBridgingRelease(value);
}

static NSString *shortened(id value) {
	NSString *text = [[value description] stringByReplacingOccurrencesOfString:@"\n" withString:@"⏎"];
	return text.length > 90 ? [[text substringToIndex:90] stringByAppendingString:@"…"] : text;
}

static CGRect placeOf(AXUIElementRef element) {
	AXValueRef place = (__bridge AXValueRef)valueOf(element, kAXPositionAttribute);
	AXValueRef size = (__bridge AXValueRef)valueOf(element, kAXSizeAttribute);
	CGRect found = CGRectZero;
	if (place) AXValueGetValue(place, kAXValueTypeCGPoint, &found.origin);
	if (size) AXValueGetValue(size, kAXValueTypeCGSize, &found.size);
	return found;
}

static NSString *described(AXUIElementRef element) {
	NSMutableString *line = [NSMutableString stringWithString:valueOf(element, kAXRoleAttribute) ?: @"?"];
	NSArray *names = @[
		@"AXSubrole", @"AXRoleDescription", @"AXTitle", @"AXDescription", @"AXValue", @"AXPlaceholderValue",
		@"AXHelp", @"AXSelectedText", @"AXSelected", @"AXFocused", @"AXEnabled", @"AXExpanded"
	];
	for (NSString *name in names) {
		id value = valueOf(element, (__bridge CFStringRef)name);
		if (!value || [value isEqual:@""]) continue;
		// Only what is unusual is worth telling.
		BOOL isUsual = [value isEqual:[name isEqual:@"AXEnabled"] ? @YES : @NO];
		if (isUsual && ![name isEqual:@"AXValue"]) continue;
		[line appendFormat:@" %@=“%@”", [name substringFromIndex:2], shortened(value)];
	}
	CGRect place = placeOf(element);
	[line appendFormat:@" (%g, %g, %g x %g)", place.origin.x, place.origin.y, place.size.width,
	                   place.size.height];
	return line;
}

static void tell(AXUIElementRef element, int depth) {
	say([[@"" stringByPaddingToLength:depth * 2 withString:@" " startingAtIndex:0]
	    stringByAppendingString:described(element)]);
	if (depth > 40) return;
	for (id child in valueOf(element, kAXChildrenAttribute)) {
		tell((__bridge AXUIElementRef)child, depth + 1);
	}
}

static AXUIElementRef find(AXUIElementRef element, NSString *name) {
	for (id attribute in @[ @"AXTitle", @"AXDescription", @"AXValue" ]) {
		id value = valueOf(element, (__bridge CFStringRef)attribute);
		if ([value isKindOfClass:NSString.class] && [value hasPrefix:name]) return element;
	}
	for (id child in valueOf(element, kAXChildrenAttribute)) {
		AXUIElementRef found = find((__bridge AXUIElementRef)child, name);
		if (found) return (AXUIElementRef)CFRetain(found);
	}
	return NULL;
}

static AXUIElementRef app(const char *pid) {
	if (!AXIsProcessTrusted()) fail(@"Nobody allowed this to control other apps");
	AXUIElementRef app = AXUIElementCreateApplication(atoi(pid));
	AXUIElementSetMessagingTimeout(app, 10);
	return app;
}

static void heard(AXObserverRef observer, AXUIElementRef element, CFStringRef what, CFDictionaryRef info,
                  void *start) {
	NSString *range = @"";
	AXValueRef selected = (__bridge AXValueRef)valueOf(element, kAXSelectedTextRangeAttribute);
	CFRange place;
	if (selected && AXValueGetValue(selected, kAXValueTypeCFRange, &place)) {
		range = [NSString stringWithFormat:@" %ld letters from %ld, line %@", place.length, place.location,
		                                   valueOf(element, kAXInsertionPointLineNumberAttribute)];
	}
	say([NSString stringWithFormat:@"%.3f %@%@ %@", CFAbsoluteTimeGetCurrent() - *(double *)start, what,
	                               range, described(element)]);
	for (id key in (__bridge NSDictionary *)info) {
		id value = ((__bridge NSDictionary *)info)[key];
		say([NSString stringWithFormat:@"        %@ = %@", key, shortened(value)]);
	}
}

/// Everything that can be asked about what has the keyboard.
static void listNames(const char *pid) {
	id focus = valueOf(app(pid), kAXFocusedUIElementAttribute);
	if (!focus) fail(@"Nothing has the keyboard");
	AXUIElementRef element = (__bridge AXUIElementRef)focus;
	CFArrayRef names = NULL;
	AXUIElementCopyAttributeNames(element, &names);
	for (NSString *name in [CFBridgingRelease(names) sortedArrayUsingSelector:@selector(compare:)]) {
		Boolean canBeSet = NO;
		AXUIElementIsAttributeSettable(element, (__bridge CFStringRef)name, &canBeSet);
		id value = valueOf(element, (__bridge CFStringRef)name);
		say([NSString stringWithFormat:@"%@%@ = %@", name, canBeSet ? @" (can be set)" : @"", shortened(value)]);
	}
	AXUIElementCopyParameterizedAttributeNames(element, &names);
	for (NSString *name in [CFBridgingRelease(names) sortedArrayUsingSelector:@selector(compare:)]) {
		say([@"? " stringByAppendingString:name]);
	}
	AXUIElementCopyActionNames(element, &names);
	for (NSString *name in CFBridgingRelease(names)) say([@"! " stringByAppendingString:name]);
}

/// Writes down what an app tells for some seconds, as VoiceOver would hear it.
static void watch(const char *pid, double seconds) {
	double start = CFAbsoluteTimeGetCurrent();
	AXUIElementRef element = app(pid);
	AXObserverRef observer = NULL;
	AXError error = AXObserverCreateWithInfoCallback(atoi(pid), heard, &observer);
	if (error) fail([NSString stringWithFormat:@"The app cannot be listened to: %d", error]);
	NSArray *all = @[
		@"AXSelectedTextChanged", @"AXValueChanged", @"AXTitleChanged", @"AXFocusedUIElementChanged",
		@"AXFocusedWindowChanged", @"AXSelectedRowsChanged", @"AXSelectedChildrenChanged",
		@"AXAnnouncementRequested", @"AXUIElementDestroyed"
	];
	for (NSString *what in all) {
		error = AXObserverAddNotification(observer, element, (__bridge CFStringRef)what, &start);
		if (error) say([NSString stringWithFormat:@"no %@: %d", what, error]);
	}
	CFRunLoopAddSource(CFRunLoopGetCurrent(), AXObserverGetRunLoopSource(observer), kCFRunLoopDefaultMode);
	CFRunLoopRunInMode(kCFRunLoopDefaultMode, seconds, false);
}

/// Presses the title of a menu with the mouse, as VoiceOver's way of doing it
/// only ends when the menu does.
static void openMenu(AXUIElementRef app, NSString *title) {
	AXUIElementRef bar = (__bridge AXUIElementRef)valueOf(app, kAXMenuBarAttribute);
	for (id item in bar ? valueOf(bar, kAXChildrenAttribute) : @[]) {
		AXUIElementRef element = (__bridge AXUIElementRef)item;
		if (![valueOf(element, kAXTitleAttribute) isEqual:title]) continue;
		CGRect place = placeOf(element);
		click(CGPointMake(CGRectGetMidX(place), CGRectGetMidY(place)), @"");
		return;
	}
	fail([NSString stringWithFormat:@"There is no menu %@", title]);
}

#pragma mark -

static void listWindows(int pid) {
	NSArray *windows = CFBridgingRelease(
	    CGWindowListCopyWindowInfo(kCGWindowListOptionOnScreenOnly, kCGNullWindowID));
	for (NSDictionary *window in windows) {
		if ([window[(id)kCGWindowOwnerPID] intValue] != pid) continue;
		CGRect place;
		CGRectMakeWithDictionaryRepresentation((CFDictionaryRef)window[(id)kCGWindowBounds], &place);
		say([NSString stringWithFormat:@"%@ %g %g %g %g %@", window[(id)kCGWindowNumber], place.origin.x,
		                               place.origin.y, place.size.width, place.size.height,
		                               window[(id)kCGWindowLayer]]);
	}
}

static void service(NSString *name, NSString *text) {
	NSPasteboard *board = [NSPasteboard pasteboardWithUniqueName];
	[board declareTypes:@[ NSPasteboardTypeString ] owner:nil];
	[board setString:text forType:NSPasteboardTypeString];
	if (!NSPerformService(name, board)) fail([NSString stringWithFormat:@"There is no service %@", name]);
}

int main(int count, const char *given[]) {
	@autoreleasepool {
		NSString *what = count > 1 ? @(given[1]) : @"";
		const char **rest = given + 2;
		int more = count - 2;
		CGPoint first = CGPointZero, second = CGPointZero;
		if (more >= 2) first = CGPointMake(atof(rest[0]), atof(rest[1]));
		if (more >= 4) second = CGPointMake(atof(rest[2]), atof(rest[3]));
		if ([what isEqual:@"screen"] && more == 2) showScreen(first.x, first.y);
		else if ([what isEqual:@"screens"]) listScreens();
		else if ([what isEqual:@"move"] && more == 2) move(first);
		else if ([what isEqual:@"click"] && more >= 2) click(first, more > 2 ? @(rest[2]) : @"");
		else if ([what isEqual:@"drag"] && more == 4) drag(first, second);
		else if ([what isEqual:@"press"] && more == 1) press(@(rest[0]));
		else if ([what isEqual:@"type"] && more == 1) type(@(rest[0]));
		else if ([what isEqual:@"windows"] && more == 1) listWindows(atoi(rest[0]));
		else if ([what isEqual:@"tell"] && more == 1) tell(app(rest[0]), 0);
		else if ([what isEqual:@"watch"] && more == 2) watch(rest[0], atof(rest[1]));
		else if ([what isEqual:@"names"] && more == 1) listNames(rest[0]);
		else if ([what isEqual:@"menu"] && more == 2) openMenu(app(rest[0]), @(rest[1]));
		else if ([what isEqual:@"focus"] && more == 1) {
			id focus = valueOf(app(rest[0]), kAXFocusedUIElementAttribute);
			if (!focus) fail(@"Nothing has the keyboard");
			say(described((__bridge AXUIElementRef)focus));
		}
		else if ([what isEqual:@"use"] && more == 2) {
			AXUIElementRef found = find(app(rest[0]), @(rest[1]));
			if (!found) fail([NSString stringWithFormat:@"There is no %s", rest[1]]);
			AXError error = AXUIElementPerformAction(found, kAXPressAction);
			if (error) fail([NSString stringWithFormat:@"%s cannot be pressed: %d", rest[1], error]);
		} else if ([what isEqual:@"service"] && more == 2) service(@(rest[0]), @(rest[1]));
		else fail(@"hands screen|screens|move|click|drag|press|type|windows|tell|focus|names|watch|menu|use|service …");
	}
	return 0;
}
