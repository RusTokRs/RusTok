forum-badge = المنتدى
forum-categories-label = التصنيفات
forum-categories-noDescription = لا يوجد وصف بعد.
forum-categories-title = خريطة المجتمع
forum-categories-grid = شبكة
forum-categories-openMatrix = فتح شبكة التصنيفات مع التصنيفات الفرعية
forum-categories-allTopics = جميع المواضيع
forum-categories-allTopicsHint = عرض المناقشات في جميع التصنيفات
forum-categories-total =
    { $count ->
        [zero] لا توجد أقسام منشورة من وحدة المنتدى.
        [one] قسم واحد منشور من وحدة المنتدى.
        [two] قسمان منشوران من وحدة المنتدى.
        [few] { $count } أقسام منشورة من وحدة المنتدى.
        [many] { $count } قسمًا منشورًا من وحدة المنتدى.
       *[other] { $count } قسم منشور من وحدة المنتدى.
    }
forum-composer-bodyPlaceholder = اكتب مشاركتك هنا. سطر فارغ يبدأ فقرة جديدة.
forum-composer-cancel = إلغاء
forum-composer-categoryPlaceholder = اختر التصنيف
forum-composer-close = إغلاق
forum-composer-draft = مسودة
forum-composer-draftActive = مسودة نشطة
forum-composer-expand = توسيع
forum-composer-minimize = تصغير
forum-composer-newTopicTitle = إنشاء موضوع جديد
forum-composer-previewEmpty = لا يوجد شيء للمعاينة بعد.
forum-composer-previewHint = معاينة مباشرة
forum-composer-quotesLabel = الاقتباسات
forum-composer-replyTitle = رد
forum-composer-submitFailed = رفض المنتدى هذه المشاركة
forum-composer-submitReply = نشر الرد
forum-composer-submitTopic = إنشاء الموضوع
forum-composer-submitting = جارٍ النشر…
forum-composer-tabPreview = معاينة
forum-composer-tabWrite = كتابة
forum-composer-tagsLabel = الوسوم (اختيارية، افصل بينها بفواصل)
forum-composer-topicTitlePlaceholder = عنوان الموضوع…
forum-error-loadStorefront = تعذر تحميل بيانات واجهة المنتدى
forum-error-updateReadState = تعذر تحديث حالة القراءة في المنتدى
forum-feed-emptyBody = انشر موضوعًا من حزمة إدارة المنتدى ليظهر في هذه الخلاصة.
forum-feed-emptyTitle = لا توجد مواضيع بعد
forum-feed-label = خلاصة المواضيع
forum-feed-loaded = تم تحميل { $count }
forum-feed-loading = جارٍ التحميل…
forum-feed-loadMore = تحميل المزيد من المواضيع
forum-feed-pageFailed = تعذر تحميل الصفحة التالية من المواضيع
forum-feed-threads =
    { $count ->
        [zero] لا توجد مواضيع
        [one] موضوع واحد
        [two] موضوعان
        [few] { $count } مواضيع
        [many] { $count } موضوعًا
       *[other] { $count } موضوع
    }
forum-feed-title = النقاشات
forum-member-replies = ردود
forum-member-solutions = حلول
forum-member-topics = مواضيع
forum-richContent-summary =
    { $count ->
        [zero] مخزّن بتنسيق `{ $format }`. المحتوى الخام فارغ.
        [one] مخزّن بتنسيق `{ $format }`. طول المحتوى الخام: حرف واحد.
        [two] مخزّن بتنسيق `{ $format }`. طول المحتوى الخام: حرفان.
        [few] مخزّن بتنسيق `{ $format }`. طول المحتوى الخام: { $count } أحرف.
        [many] مخزّن بتنسيق `{ $format }`. طول المحتوى الخام: { $count } حرفًا.
       *[other] مخزّن بتنسيق `{ $format }`. طول المحتوى الخام: { $count } حرف.
    }
forum-subtitle = واجهة متجر مستوحاة من NodeBB تقرأ التصنيفات وخلاصة المواضيع وردود النقاش عبر عقد GraphQL العام لوحدة المنتدى.
forum-thread-loaded = تم تحميل { $count }
forum-thread-loading = جارٍ التحميل…
forum-thread-loadMore = تحميل المزيد من الردود
forum-thread-markRead = وضع علامة مقروء على الموضوع
forum-thread-markingRead = جارٍ وضع علامة مقروء…
forum-thread-share = نسخ رابط الموضوع
forum-thread-shareCopied = تم نسخ رابط الموضوع
forum-thread-shareFailed = تعذر نسخ الرابط
forum-thread-permalink = فتح رابط الموضوع
forum-thread-noReplies = لا توجد ردود بعد.
forum-thread-openBody = اختر موضوعًا من الخلاصة لقراءة المشاركة الافتتاحية وأحدث الردود.
forum-thread-openTitle = افتح موضوعًا
forum-thread-pageFailed = تعذر تحميل الصفحة التالية من الردود
forum-thread-quote = اقتباس
forum-thread-quoteTitle = اقتباس هذا الرد
forum-thread-report = إبلاغ
forum-thread-reportTitle = الإبلاغ عن هذا المحتوى
forum-thread-reportReason = السبب
forum-thread-reportSubmit = إرسال البلاغ
forum-thread-reportPending = جارٍ الإرسال…
forum-thread-reportDone = تم إرسال البلاغ
forum-thread-reportFailed = تعذر إرسال البلاغ
forum-thread-repliesTitle = الردود
forum-thread-repliesTotal = الإجمالي { $count }
forum-thread-reply = رد
forum-thread-replyClosed = الردود مغلقة في هذا الموضوع.
forum-thread-slug = المعرّف النصي: { $slug }
forum-timeline-loaded =
    { $count ->
        [one] تم تحميل { $count } مشاركة
        [two] تم تحميل { $count } مشاركتين
        [few] تم تحميل { $count } مشاركات
       *[other] تم تحميل { $count } مشاركة
    }
forum-timeline-toEnd = انتقل إلى النهاية
forum-timeline-postNumber = رقم المنشور
forum-timeline-jumpToPost = انتقل إلى المنشور
forum-timeline-continueToPost = تابع إلى المنشور
forum-timeline-postUnavailable = لا يوجد منشور بهذا الرقم في هذه المناقشة.
forum-timeline-toTop = الانتقال إلى أول مشاركة
forum-timeline-total =
    { $count ->
        [one] { $count } مشاركة في هذا الموضوع
        [two] { $count } مشاركتان في هذا الموضوع
        [few] { $count } مشاركات في هذا الموضوع
       *[other] { $count } مشاركة في هذا الموضوع
    }
forum-title = مواضيع المجتمع من حزمة الوحدة
forum-topic-locked = مغلق
forum-topic-statusOpen = مفتوحة
forum-topic-statusClosed = مغلقة
forum-topic-statusArchived = مؤرشفة
forum-topic-statusPending = قيد المراجعة
forum-topic-statusApproved = مقبول
forum-topic-statusRejected = مرفوض
forum-topic-statusFlagged = مُبلَّغ عنه
forum-topic-statusHidden = مخفي
forum-topic-statusDeleted = محذوف
forum-topic-pinned = مثبّت
forum-topic-replies = الردود
forum-topic-slug = المعرّف النصي للموضوع: { $slug }
forum-topic-unreadCount = { $count } غير مقروء
forum-topic-updatedUnread = محدّث
forum-view-categories = التصنيفات
forum-view-discussions = النقاشات

# Owner-selected topic feeds
forum-feed-latest = الأحدث
forum-feed-top = الأكثر نقاشًا
forum-feed-unread = غير المقروءة
forum-feed-solved = المحلولة
forum-feed-backToDiscussions = العودة إلى النقاشات
forum-feed-searchLink = رابط إلى هذا البحث
forum-feed-search = البحث في المناقشات
forum-feed-clear = مسح المرشحات
forum-feed-tagFilter = المواضيع حسب الوسم
forum-feed-clearTag = إزالة الوسم
forum-feed-noMatches = لا توجد مناقشات مطابقة
forum-feed-noMatchesBody = لا توجد مواضيع تطابق الخلاصة أو البحث المحدد.
forum-feed-newTopic = موضوع جديد
forum-topic-solved = محلولة
forum-topic-jumpToSolution = الانتقال إلى الإجابة المقبولة
forum-reply-acceptedAnswer = الإجابة المقبولة
forum-reply-acceptSolution = قبول الإجابة
forum-reply-removeSolution = إزالة علامة الإجابة المقبولة
forum-topic-solutionChanged = تغيّرت الإجابة المقبولة. أعد تحميل المناقشة لعرضها.
forum-topic-errorChangeSolution = تعذّر تحديث الإجابة المقبولة.
forum-topic-reloadSolution = إعادة تحميل المناقشة

forum-thread-openHistoricalQuote = فتح الاقتباس التاريخي
forum-thread-closeHistoricalQuote = إغلاق الاقتباس التاريخي
forum-thread-loadingHistoricalQuote = جارٍ تحميل الاقتباس التاريخي…
forum-thread-historicalQuoteUnavailable = الاقتباس التاريخي غير متاح

forum-categories-subcategories = التصنيفات الفرعية
forum-categories-overviewRootCount = التصنيفات الرئيسية: { $count }
forum-categories-overviewTotalCount = إجمالي التصنيفات: { $count }
forum-categories-overviewSubcategoryCount = التصنيفات الفرعية: { $count }
forum-categories-overviewTopicCount = المواضيع: { $count }
forum-categories-overviewReplyCount = الردود: { $count }
forum-categories-overviewLanguage = اللغة
forum-categories-overviewFilter = تصفية التصنيفات أو التصنيفات الفرعية…
forum-categories-overviewClear = مسح
forum-categories-overviewEmpty = لم يتم العثور على تصنيفات مطابقة
forum-categories-overviewEmptyHint = جرّب عبارة أخرى أو امسح عامل التصفية.
forum-categories-overviewBrowse = تصفح
forum-categories-overviewTotalsHint = قد تشمل إجماليات التصنيفات مواضيع وردودًا غير مرئية لك.
forum-thread-contents = في هذه المناقشة
forum-thread-relatedTopics = مواضيع أخرى في هذه الفئة
forum-thread-inReplyToPost = ردًا على المشاركة رقم { $number }
forum-thread-jumpIncomplete = هناك ردود أخرى. استخدم «انتقل إلى النهاية» مرة أخرى للمتابعة.
forum-thread-linkedReplyUnavailable = الرد المشار إليه غير متاح.
forum-thread-continueToReply = متابعة البحث عن الرد المرتبط
forum-thread-replyPermalink = رابط الرد
forum-thread-cursorStalled = تعذّر الانتقال إلى الصفحة التالية من الردود.

forum-cover-edit = تعديل غلاف الموضوع
forum-cover-image = الصورة
forum-cover-none = بدون غلاف
forum-cover-current = الغلاف الحالي
forum-cover-save = حفظ الغلاف
forum-cover-reload = إعادة تحميل محرر الغلاف
forum-cover-loading = جارٍ التحميل…
forum-cover-unavailable = الغلاف غير متاح أو تغير. أعد التحميل قبل المحاولة.
forum-cover-upload = رفع صورة
forum-cover-uploadHint = صور PNG أو JPEG أو WebP حتى 2 ميبيبايت. يلزم إذن إنشاء الوسائط.
forum-cover-uploaded = تم رفع الصورة وتحديدها. احفظ الغلاف لتطبيقها.
forum-cover-uploadPending = تم رفع الصورة لكنها ليست جاهزة بعد. أعد تحميل المحرر للتحقق.
forum-cover-uploadFailed = تعذر تأكيد رفع الصورة. أعد تحميل المحرر قبل المحاولة مجددًا.
