// What both kinds of elements answer. Included in each of them.
- (NSAccessibilityRole)accessibilityRole { return NSAccessibilityTextAreaRole; }
- (NSString *)accessibilityTitle { return @"notes.txt"; }
- (BOOL)isAccessibilityElement { return YES; }
- (BOOL)isAccessibilityFocused { return YES; }
- (BOOL)isAccessibilityEnabled { return YES; }
- (void)setAccessibilityFocused:(BOOL)focused {}
- (id)accessibilityValue { return [text copy]; }
- (void)setAccessibilityValue:(id)value {}
- (NSInteger)accessibilityNumberOfCharacters { return text.length; }
- (NSString *)accessibilitySelectedText { return [text substringWithRange:selected]; }
- (void)setAccessibilitySelectedText:(NSString *)value {}
- (NSRange)accessibilitySelectedTextRange { return selected; }
- (void)setAccessibilitySelectedTextRange:(NSRange)range { selected = range; }
- (NSArray<NSValue *> *)accessibilitySelectedTextRanges { return @[ [NSValue valueWithRange:selected] ]; }
- (void)setAccessibilitySelectedTextRanges:(NSArray *)ranges {}
- (NSRange)accessibilityVisibleCharacterRange { return NSMakeRange(0, text.length); }
- (void)setAccessibilityVisibleCharacterRange:(NSRange)range {}
- (NSRange)accessibilitySharedCharacterRange { return NSMakeRange(0, text.length); }
- (NSArray *)accessibilitySharedTextUIElements { return @[ self ]; }
- (NSInteger)accessibilityInsertionPointLineNumber { return lineOf(head); }
- (NSRange)accessibilityRangeForLine:(NSInteger)line { return lines()[line].rangeValue; }
- (NSString *)accessibilityStringForRange:(NSRange)range {
	return NSMaxRange(range) <= text.length ? [text substringWithRange:range] : nil;
}
- (NSAttributedString *)accessibilityAttributedStringForRange:(NSRange)range {
	NSString *part = [self accessibilityStringForRange:range];
	return part ? [[NSAttributedString alloc] initWithString:part] : nil;
}
- (NSRect)accessibilityFrameForRange:(NSRange)range { return self.accessibilityFrame; }
- (NSInteger)accessibilityLineForIndex:(NSInteger)index { return lineOf(index); }
- (NSRange)accessibilityRangeForIndex:(NSInteger)index { return NSMakeRange(index, 1); }
- (NSRange)accessibilityRangeForPosition:(NSPoint)point { return NSMakeRange(0, 1); }
- (NSRange)accessibilityStyleRangeForIndex:(NSInteger)index { return NSMakeRange(0, text.length); }
- (NSData *)accessibilityRTFForRange:(NSRange)range { return nil; }
- (BOOL)isAccessibilitySelectorAllowed:(SEL)selector {
	NSString *name = NSStringFromSelector(selector);
	for (NSString *flag in switched()) {
		if ([switched()[flag] containsObject:name]) return has(flag);
	}
	return [super isAccessibilitySelectorAllowed:selector];
}
