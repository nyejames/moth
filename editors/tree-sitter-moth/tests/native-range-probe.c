#include <tree_sitter/api.h>

#include <dlfcn.h>
#include <errno.h>
#include <inttypes.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

static char *read_file(const char *path, uint32_t *length) {
    FILE *file = fopen(path, "rb");
    if (!file) {
        perror(path);
        return NULL;
    }
    char *bytes = NULL;
    long size;
    if (fseek(file, 0, SEEK_END) == 0 && (size = ftell(file)) >= 0 &&
        (uintmax_t)size <= UINT32_MAX && (uintmax_t)size < SIZE_MAX &&
        fseek(file, 0, SEEK_SET) == 0) {
        // Keep even the zero-length input backed by a valid pointer.
        bytes = malloc(size ? (size_t)size : 1);
        if (bytes && fread(bytes, 1, (size_t)size, file) == (size_t)size) {
            *length = (uint32_t)size;
            fclose(file);
            return bytes;
        }
    }
    fprintf(stderr, "%s: could not read a file of at most %" PRIu32 " bytes\n",
            path, UINT32_MAX);
    free(bytes);
    fclose(file);
    return NULL;
}

static bool parse_offset(const char *argument, uint32_t *offset) {
    if (*argument < '0' || *argument > '9') return false;
    char *end;
    errno = 0;
    uintmax_t value = strtoumax(argument, &end, 10);
    if (errno || *end || value > UINT32_MAX) return false;
    *offset = (uint32_t)value;
    return true;
}

static TSPoint point_at(const char *source, uint32_t *offset, TSPoint point, uint32_t end) {
    // Tree-sitter points count LF-delimited rows and bytes (not code points) per row.
    while (*offset < end) {
        if (source[(*offset)++] == '\n') {
            point.row++;
            point.column = 0;
        } else {
            point.column++;
        }
    }
    return point;
}

static bool is_utf8_boundary(const char *source, uint32_t length, uint32_t offset) {
    return offset == length || ((unsigned char)source[offset] & 0xc0) != 0x80;
}

static bool set_ranges(TSParser *parser, const char *source, uint32_t length,
                       uint32_t count, char **arguments) {
    if (count == 0) return true;
    TSRange *ranges = calloc(count, sizeof(*ranges));
    if (!ranges) {
        fputs("could not allocate included ranges\n", stderr);
        return false;
    }
    uint32_t offset = 0;
    TSPoint point = {0, 0};
    bool valid = true;
    for (uint32_t i = 0; i < count; i++) {
        TSRange *range = &ranges[i];
        if (!parse_offset(arguments[2 * i], &range->start_byte) ||
            !parse_offset(arguments[2 * i + 1], &range->end_byte) ||
            range->start_byte < offset || range->end_byte <= range->start_byte ||
            range->end_byte > length ||
            !is_utf8_boundary(source, length, range->start_byte) ||
            !is_utf8_boundary(source, length, range->end_byte)) {
            fprintf(stderr, "invalid included byte range %" PRIu32 ": [%s, %s)\n",
                    i, arguments[2 * i], arguments[2 * i + 1]);
            valid = false;
            break;
        }
        range->start_point = point = point_at(source, &offset, point, range->start_byte);
        range->end_point = point = point_at(source, &offset, point, range->end_byte);
    }
    if (valid && !ts_parser_set_included_ranges(parser, ranges, count)) {
        fputs("Tree-sitter rejected the included ranges\n", stderr);
        valid = false;
    }
    free(ranges);
    return valid;
}

static void print_json_string(const char *bytes, size_t length) {
    putchar('"');
    for (size_t i = 0; i < length; i++) {
        unsigned char byte = (unsigned char)bytes[i];
        if (byte == '"' || byte == '\\') {
            putchar('\\');
            putchar(byte);
        } else if (byte < 0x20) {
            printf("\\u%04x", (unsigned)byte);
        } else {
            putchar(byte);
        }
    }
    putchar('"');
}

static void print_captures(const TSQuery *query, TSQueryCursor *cursor) {
    TSQueryMatch match;
    uint32_t index;
    bool first = true;
    while (ts_query_cursor_next_capture(cursor, &match, &index)) {
        TSQueryCapture capture = match.captures[index];
        uint32_t length;
        const char *name = ts_query_capture_name_for_id(query, capture.index, &length);
        if (!first) putchar(',');
        first = false;
        fputs("{\"name\":", stdout);
        print_json_string(name, length);
        printf(",\"start\":%" PRIu32 ",\"end\":%" PRIu32 "}",
               ts_node_start_byte(capture.node), ts_node_end_byte(capture.node));
    }
}

int main(int argc, char **argv) {
    if (argc < 5 || (argc - 5) % 2) {
        fprintf(stderr, "usage: %s LIBRARY SYMBOL SOURCE QUERY_OR_EMPTY [START END ...]\n", argv[0]);
        return EXIT_FAILURE;
    }
    void *library = dlopen(argv[1], RTLD_NOW | RTLD_LOCAL);
    if (!library) {
        fprintf(stderr, "%s: %s\n", argv[1], dlerror());
        return EXIT_FAILURE;
    }

    TSParser *parser = NULL;
    TSTree *tree = NULL;
    TSQuery *query = NULL;
    TSQueryCursor *cursor = NULL;
    char *source = NULL;
    char *query_source = NULL;
    char *shape = NULL;
    int result = EXIT_FAILURE;

    const TSLanguage *(*entry)(void) = (const TSLanguage *(*)(void))dlsym(library, argv[2]);
    if (!entry) {
        fprintf(stderr, "%s: missing parser symbol %s\n", argv[1], argv[2]);
        goto cleanup;
    }
    const TSLanguage *language = entry();
    parser = ts_parser_new();
    if (!language || !ts_parser_set_language(parser, language)) {
        fprintf(stderr, "%s: parser language is null or has unsupported ABI %" PRIu32
                " (expected %d–%d)\n", argv[1], language ? ts_language_abi_version(language) : 0,
                TREE_SITTER_MIN_COMPATIBLE_LANGUAGE_VERSION, TREE_SITTER_LANGUAGE_VERSION);
        goto cleanup;
    }

    uint32_t length;
    source = read_file(argv[3], &length);
    if (!source || !set_ranges(parser, source, length, (uint32_t)(argc - 5) / 2, argv + 5)) {
        goto cleanup;
    }
    tree = ts_parser_parse_string(parser, NULL, source, length);
    if (!tree) {
        fputs("Tree-sitter failed to parse the input\n", stderr);
        goto cleanup;
    }
    TSNode root = ts_tree_root_node(tree);
    shape = ts_node_string(root);
    if (*argv[4]) {
        query_source = read_file(argv[4], &length);
        if (!query_source) goto cleanup;
        uint32_t error_offset;
        TSQueryError error_type;
        query = ts_query_new(language, query_source, length, &error_offset, &error_type);
        if (!query) {
            fprintf(stderr, "%s: invalid Tree-sitter query at byte %" PRIu32 " (error %d)\n",
                    argv[4], error_offset, error_type);
            goto cleanup;
        }
        for (uint32_t i = 0; i < ts_query_pattern_count(query); i++) {
            uint32_t steps;
            ts_query_predicates_for_pattern(query, i, &steps);
            if (steps) {
                fprintf(stderr, "%s: native witness queries do not support predicates or directives\n",
                        argv[4]);
                goto cleanup;
            }
        }
        cursor = ts_query_cursor_new();
        ts_query_cursor_exec(cursor, query, root);
    }

    printf("{\"abi\":%" PRIu32 ",\"tree\":", ts_language_abi_version(language));
    print_json_string(shape, strlen(shape));
    fputs(",\"captures\":[", stdout);
    if (cursor) print_captures(query, cursor);
    puts("]}");
    if (cursor && ts_query_cursor_did_exceed_match_limit(cursor)) {
        fputs("native witness query exceeded the Tree-sitter match limit\n", stderr);
        goto cleanup;
    }
    if (fflush(stdout) == 0 && !ferror(stdout)) result = EXIT_SUCCESS;

cleanup:
    if (cursor) ts_query_cursor_delete(cursor);
    if (query) ts_query_delete(query);
    if (tree) ts_tree_delete(tree);
    if (parser) ts_parser_delete(parser);
    free(shape);
    free(query_source);
    free(source);
    dlclose(library);
    return result;
}
