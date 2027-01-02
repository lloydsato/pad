// Finds out what VoiceOver needs to hear about a text that is not one of the
// system's own. Every letter of the argument switches something on:
//   p  a plain notification when the selection changes
//   i  one that says how it changed
//   c  a plain notification when the text changes
//   N  the view itself is the text, not an element in it
// and the rest, see switched(), something that can be asked.
#import <Cocoa/Cocoa.h>

static NSString *flags = @"";
static BOOL has(NSString *flag) { return [flags containsString:flag]; }

static NSMutableString *text;
static NSRange selected;
static NSUInteger anchor, head;

static NSDictionary<NSString *, NSArray *> *switched(void) {
	static NSDictionary *all;
	if (!all) {
		all = @{
			@"v" : @[ @"accessibilityValue" ],
			@"V" : @[ @"setAccessibilityValue:" ],
			@"s" : @[ @"setAccessibilitySelectedTextRange:" ],
			@"S" : @[ @"setAccessibilitySelectedText:" ],
			@"F" : @[ @"setAccessibilityFocused:" ],
			@"r" : @[ @"accessibilityVisibleCharacterRange" ],
			@"x" : @[ @"setAccessibilityVisibleCharacterRange:" ],
			@"R" : @[ @"accessibilitySelectedTextRanges", @"setAccessibilitySelectedTextRanges:" ],
			@"h" : @[ @"accessibilitySharedCharacterRange", @"accessibilitySharedTextUIElements" ],
			@"P" : @[
				@"accessibilityRangeForPosition:", @"accessibilityStyleRangeForIndex:",
				@"accessibilityRTFForRange:"
			],
			@"k" : @[ @"accessibilityChildren" ],
		};
	}
	return all;
}

static NSArray<NSValue *> *lines(void) {
	NSMutableArray *lines = [NSMutableArray array];
	NSUInteger start = 0;
	for (NSUInteger i = 0; i < text.length; i++) {
		if ([text characterAtIndex:i] != '\n') continue;
		[lines addObject:[NSValue valueWithRange:NSMakeRange(start, i + 1 - start)]];
		start = i + 1;
	}
	[lines addObject:[NSValue valueWithRange:NSMakeRange(start, text.length - start)]];
	return lines;
}
static NSInteger lineOf(NSUInteger index) {
	NSArray<NSValue *> *all = lines();
	for (NSUInteger i = 0; i < all.count; i++) {
		if (index < NSMaxRange(all[i].rangeValue)) return i;
	}
	return all.count - 1;
}

@interface Node : NSAccessibilityElement
@property(weak) NSView *view;
@end

@implementation Node
- (id)accessibilityParent { return NSAccessibilityUnignoredAncestor(self.view); }
- (id)accessibilityWindow { return self.view.window; }
- (id)accessibilityTopLevelUIElement { return self.view.window; }
- (NSArray *)accessibilityChildren { return @[]; }
- (NSRect)accessibilityFrame {
	return [self.view.window convertRectToScreen:[self.view convertRect:self.view.bounds toView:nil]];
}
#include "text.inc"
@end

@interface Page : NSView
- (id)element;
@end

/// The view around the text.
@interface Around : Page
@property Node *node;
@end
@implementation Around
- (id)element { return self.node; }
- (BOOL)isAccessibilityElement { return NO; }
- (NSArray *)accessibilityChildren { return @[ self.node ]; }
- (id)accessibilityFocusedUIElement { return self.node; }
- (id)accessibilityHitTest:(NSPoint)point { return self.node; }
@end

/// The view that is the text.
@interface Itself : Page
@end
@implementation Itself
- (id)element { return self; }
#include "text.inc"
@end

@implementation Page
- (id)element { return nil; }
- (BOOL)acceptsFirstResponder { return YES; }
- (void)drawRect:(NSRect)rect {
	[NSColor.whiteColor set];
	NSRectFill(rect);
	[text drawAtPoint:NSMakePoint(20, 20) withAttributes:nil];
}

// kind: 2 moved, 3 grew. Directions: 1 start, 2 end, 3 before, 4 after.
// Steps: 1 letter, 2 word, 3 line.
- (void)tellKind:(int)kind direction:(int)direction step:(int)step {
	id element = self.element;
	if (has(@"p")) NSAccessibilityPostNotification(element, NSAccessibilitySelectedTextChangedNotification);
	if (!has(@"i")) return;
	NSDictionary *info = @{
		@"AXTextStateChangeType" : @(kind),
		@"AXTextSelectionDirection" : @(direction),
		@"AXTextSelectionGranularity" : @(step),
		@"AXTextSelectionChangedFocus" : @NO,
		@"AXTextChangeElement" : element,
	};
	NSAccessibilityPostNotificationWithUserInfo(element, NSAccessibilitySelectedTextChangedNotification, info);
}

- (void)keyDown:(NSEvent *)event {
	unichar key = [event.charactersIgnoringModifiers characterAtIndex:0];
	BOOL grows = event.modifierFlags & NSEventModifierFlagShift;
	NSUInteger line = lineOf(head);
	int direction = 4, step = 1;
	NSArray<NSValue *> *all = lines();
	if (key == NSRightArrowFunctionKey) {
		head = MIN(head + 1, text.length);
	} else if (key == NSLeftArrowFunctionKey) {
		head = head ? head - 1 : 0;
		direction = 3;
	} else if (key == NSDownArrowFunctionKey || key == NSUpArrowFunctionKey) {
		BOOL down = key == NSDownArrowFunctionKey;
		NSUInteger column = head - all[line].rangeValue.location;
		NSUInteger to = down ? MIN(line + 1, all.count - 1) : line ? line - 1 : 0;
		NSRange next = all[to].rangeValue;
		head = next.location + MIN(column, next.length ? next.length - 1 : 0);
		step = 3;
		direction = down ? 4 : 3;
	} else {
		if (key == NSDeleteCharacter) {
			if (!head) return;
			head--;
			[text deleteCharactersInRange:NSMakeRange(head, 1)];
		} else {
			[text insertString:event.characters atIndex:head];
			head += event.characters.length;
		}
		anchor = head;
		selected = NSMakeRange(head, 0);
		self.needsDisplay = YES;
		if (has(@"p")) {
			NSAccessibilityPostNotification(self.element, NSAccessibilitySelectedTextChangedNotification);
		}
		if (has(@"c")) NSAccessibilityPostNotification(self.element, NSAccessibilityValueChangedNotification);
		return;
	}
	if (!grows) anchor = head;
	selected = NSMakeRange(MIN(anchor, head), MAX(anchor, head) - MIN(anchor, head));
	[self tellKind:grows ? 3 : 2 direction:direction step:step];
}
@end

int main(int count, const char *given[]) {
	@autoreleasepool {
		flags = count > 1 ? @(given[1]) : @"";
		text = [@"first line\nsecond one\nthird here\nfourth and last\n" mutableCopy];
		NSApplication *app = NSApplication.sharedApplication;
		[app setActivationPolicy:NSApplicationActivationPolicyRegular];
		NSWindow *window =
		    [[NSWindow alloc] initWithContentRect:NSMakeRect(200, 200, 600, 400)
		                                styleMask:NSWindowStyleMaskTitled | NSWindowStyleMaskClosable
		                                  backing:NSBackingStoreBuffered
		                                    defer:NO];
		window.title = [@"test " stringByAppendingString:flags];
		NSRect frame = NSMakeRect(0, 0, 600, 400);
		Page *page;
		if (has(@"N")) {
			page = [[Itself alloc] initWithFrame:frame];
		} else {
			Around *around = [[Around alloc] initWithFrame:frame];
			around.node = [Node new];
			around.node.view = around;
			page = around;
		}
		window.contentView = page;
		[window makeFirstResponder:page];
		[window makeKeyAndOrderFront:nil];
		[app activateIgnoringOtherApps:YES];
		[app run];
	}
	return 0;
}
