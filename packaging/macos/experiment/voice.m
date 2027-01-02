// Finds out what VoiceOver needs to hear about a text that is not one of the
// system's own. Every letter of the argument switches something on:
//   p  a plain notification when the selection changes
//   i  one that says how it changed
//   t  one that only says whether it moved or grew
//   v  the text has a value
//   c  a plain notification when the text changes
//   e  one that says how it changed
//   w  the same as i, told for the window too
#import <Cocoa/Cocoa.h>

static NSString *flags = @"";
static BOOL has(NSString *flag) { return [flags containsString:flag]; }

@interface Node : NSAccessibilityElement
@property(weak) NSView *view;
@property NSMutableString *text;
@property NSRange selected;
@property NSUInteger anchor, head;
@end

@implementation Node
- (NSArray<NSValue *> *)lines {
	NSMutableArray *lines = [NSMutableArray array];
	NSUInteger start = 0;
	for (NSUInteger i = 0; i < self.text.length; i++) {
		if ([self.text characterAtIndex:i] != '\n') continue;
		[lines addObject:[NSValue valueWithRange:NSMakeRange(start, i + 1 - start)]];
		start = i + 1;
	}
	[lines addObject:[NSValue valueWithRange:NSMakeRange(start, self.text.length - start)]];
	return lines;
}
- (NSInteger)lineOf:(NSUInteger)index {
	NSArray<NSValue *> *lines = self.lines;
	for (NSUInteger i = 0; i < lines.count; i++) {
		if (index < NSMaxRange(lines[i].rangeValue)) return i;
	}
	return lines.count - 1;
}
- (id)accessibilityParent { return NSAccessibilityUnignoredAncestor(self.view); }
- (id)accessibilityWindow { return self.view.window; }
- (id)accessibilityTopLevelUIElement { return self.view.window; }
- (NSRect)accessibilityFrame {
	return [self.view.window convertRectToScreen:[self.view convertRect:self.view.bounds toView:nil]];
}
- (NSAccessibilityRole)accessibilityRole { return NSAccessibilityTextAreaRole; }
- (NSString *)accessibilityTitle { return @"notes.txt"; }
- (BOOL)isAccessibilityElement { return YES; }
- (BOOL)isAccessibilityFocused { return YES; }
- (BOOL)isAccessibilityEnabled { return YES; }
- (id)accessibilityValue { return has(@"v") ? [self.text copy] : nil; }
- (NSInteger)accessibilityNumberOfCharacters { return self.text.length; }
- (NSString *)accessibilitySelectedText { return [self.text substringWithRange:self.selected]; }
- (NSRange)accessibilitySelectedTextRange { return self.selected; }
- (NSInteger)accessibilityInsertionPointLineNumber { return [self lineOf:self.head]; }
- (NSRange)accessibilityRangeForLine:(NSInteger)line { return self.lines[line].rangeValue; }
- (NSString *)accessibilityStringForRange:(NSRange)range {
	return NSMaxRange(range) <= self.text.length ? [self.text substringWithRange:range] : nil;
}
- (NSAttributedString *)accessibilityAttributedStringForRange:(NSRange)range {
	NSString *part = [self accessibilityStringForRange:range];
	return part ? [[NSAttributedString alloc] initWithString:part] : nil;
}
- (NSRect)accessibilityFrameForRange:(NSRange)range { return self.accessibilityFrame; }
- (NSInteger)accessibilityLineForIndex:(NSInteger)index { return [self lineOf:index]; }
- (NSRange)accessibilityRangeForIndex:(NSInteger)index { return NSMakeRange(index, 1); }
@end

@interface Page : NSView
@property Node *node;
@end

@implementation Page
- (BOOL)acceptsFirstResponder { return YES; }
- (BOOL)isAccessibilityElement { return NO; }
- (NSArray *)accessibilityChildren { return @[ self.node ]; }
- (id)accessibilityFocusedUIElement { return self.node; }
- (id)accessibilityHitTest:(NSPoint)point { return self.node; }
- (void)drawRect:(NSRect)rect {
	[NSColor.whiteColor set];
	NSRectFill(rect);
	[self.node.text drawAtPoint:NSMakePoint(20, 20) withAttributes:nil];
}

// kind: 2 moved, 3 grew. Directions: 1 start, 2 end, 3 before, 4 after.
// Steps: 1 letter, 2 word, 3 line.
- (void)tellKind:(int)kind direction:(int)direction step:(int)step {
	Node *node = self.node;
	if (has(@"p")) NSAccessibilityPostNotification(node, NSAccessibilitySelectedTextChangedNotification);
	NSMutableDictionary *info = [NSMutableDictionary dictionary];
	if (has(@"i") || has(@"t") || has(@"w")) info[@"AXTextStateChangeType"] = @(kind);
	if (has(@"i") || has(@"w")) {
		info[@"AXTextSelectionDirection"] = @(direction);
		info[@"AXTextSelectionGranularity"] = @(step);
		info[@"AXTextSelectionChangedFocus"] = @NO;
		info[@"AXTextChangeElement"] = node;
	}
	if (!info.count) return;
	NSAccessibilityPostNotificationWithUserInfo(node, NSAccessibilitySelectedTextChangedNotification, info);
	if (has(@"w")) {
		NSAccessibilityPostNotificationWithUserInfo(self.window, NSAccessibilitySelectedTextChangedNotification,
		                                            info);
	}
}

// kind: 1 deleted, 3 typed.
- (void)tellEdit:(int)kind text:(NSString *)text {
	if (has(@"c")) NSAccessibilityPostNotification(self.node, NSAccessibilityValueChangedNotification);
	if (!has(@"e")) return;
	NSDictionary *change = @{
		@"AXTextEditType" : @(kind),
		@"AXTextChangeValue" : text,
		@"AXTextChangeValueLength" : @(text.length),
	};
	NSDictionary *info = @{
		@"AXTextStateChangeType" : @1,
		@"AXTextChangeValues" : @[ change ],
		@"AXTextChangeElement" : self.node,
	};
	NSAccessibilityPostNotificationWithUserInfo(self.node, NSAccessibilityValueChangedNotification, info);
}

- (void)keyDown:(NSEvent *)event {
	Node *node = self.node;
	unichar key = [event.charactersIgnoringModifiers characterAtIndex:0];
	BOOL grows = event.modifierFlags & NSEventModifierFlagShift;
	NSUInteger head = node.head, line = [node lineOf:head];
	int direction = 4, step = 1;
	NSArray<NSValue *> *lines = node.lines;
	if (key == NSRightArrowFunctionKey) {
		head = MIN(head + 1, node.text.length);
	} else if (key == NSLeftArrowFunctionKey) {
		head = head ? head - 1 : 0;
		direction = 3;
	} else if (key == NSDownArrowFunctionKey) {
		NSUInteger column = head - lines[line].rangeValue.location;
		NSRange next = lines[MIN(line + 1, lines.count - 1)].rangeValue;
		head = next.location + MIN(column, next.length ? next.length - 1 : 0);
		step = 3;
	} else if (key == NSUpArrowFunctionKey) {
		NSUInteger column = head - lines[line].rangeValue.location;
		NSRange next = lines[line ? line - 1 : 0].rangeValue;
		head = next.location + MIN(column, next.length ? next.length - 1 : 0);
		step = 3;
		direction = 3;
	} else if (key == NSDeleteCharacter) {
		if (!head) return;
		NSRange gone = NSMakeRange(head - 1, 1);
		NSString *was = [node.text substringWithRange:gone];
		[node.text deleteCharactersInRange:gone];
		node.head = node.anchor = head - 1;
		node.selected = NSMakeRange(head - 1, 0);
		self.needsDisplay = YES;
		[self tellEdit:1 text:was];
		if (has(@"p")) {
			NSAccessibilityPostNotification(node, NSAccessibilitySelectedTextChangedNotification);
		}
		return;
	} else {
		[node.text insertString:event.characters atIndex:head];
		node.head = node.anchor = head + event.characters.length;
		node.selected = NSMakeRange(node.head, 0);
		self.needsDisplay = YES;
		[self tellEdit:3 text:event.characters];
		if (has(@"p")) {
			NSAccessibilityPostNotification(node, NSAccessibilitySelectedTextChangedNotification);
		}
		return;
	}
	node.head = head;
	if (!grows) node.anchor = head;
	node.selected = NSMakeRange(MIN(node.anchor, head), MAX(node.anchor, head) - MIN(node.anchor, head));
	[self tellKind:grows ? 3 : 2 direction:direction step:step];
}
@end

int main(int count, const char *given[]) {
	@autoreleasepool {
		flags = count > 1 ? @(given[1]) : @"";
		NSApplication *app = NSApplication.sharedApplication;
		[app setActivationPolicy:NSApplicationActivationPolicyRegular];
		NSWindow *window =
		    [[NSWindow alloc] initWithContentRect:NSMakeRect(200, 200, 600, 400)
		                                styleMask:NSWindowStyleMaskTitled | NSWindowStyleMaskClosable
		                                  backing:NSBackingStoreBuffered
		                                    defer:NO];
		window.title = [@"test " stringByAppendingString:flags];
		Page *page = [[Page alloc] initWithFrame:NSMakeRect(0, 0, 600, 400)];
		Node *node = [Node new];
		node.view = page;
		node.text = [@"first line\nsecond one\nthird here\nfourth and last\n" mutableCopy];
		page.node = node;
		window.contentView = page;
		[window makeFirstResponder:page];
		[window makeKeyAndOrderFront:nil];
		[app activateIgnoringOtherApps:YES];
		[app run];
	}
	return 0;
}
