#pragma once

// Minimal self-contained OpenGL extension loader header substituting for <GL/glew.h>
// for Live2D Cubism Native Framework's OpenGL renderer on Windows and Linux.
// Eliminates any external GLEW dependency while sharing one proc table across all TUs.

#include <stddef.h>
#include <stdint.h>

#ifdef _WIN32
#ifndef WIN32_LEAN_AND_MEAN
#define WIN32_LEAN_AND_MEAN
#endif
#ifndef NOMINMAX
#define NOMINMAX
#endif
#include <windows.h>
#ifndef APIENTRY
#define APIENTRY __stdcall
#endif
#else
#ifndef APIENTRY
#define APIENTRY
#endif
#endif

#ifndef GL_GLEXT_PROTOTYPES
// Keep system <GL/gl.h> from declaring conflicting extension prototypes on Linux.
#endif
#include <GL/gl.h>

typedef char GLchar;
typedef ptrdiff_t GLsizeiptr;
typedef ptrdiff_t GLintptr;

// OpenGL constants used by Cubism Framework OpenGL renderer.
#ifndef GL_ACTIVE_TEXTURE
#define GL_ACTIVE_TEXTURE 0x84E0
#endif
#ifndef GL_ARRAY_BUFFER
#define GL_ARRAY_BUFFER 0x8892
#endif
#ifndef GL_ARRAY_BUFFER_BINDING
#define GL_ARRAY_BUFFER_BINDING 0x8894
#endif
#ifndef GL_BLEND_DST_ALPHA
#define GL_BLEND_DST_ALPHA 0x80CA
#endif
#ifndef GL_BLEND_DST_RGB
#define GL_BLEND_DST_RGB 0x80C8
#endif
#ifndef GL_BLEND_SRC_ALPHA
#define GL_BLEND_SRC_ALPHA 0x80CB
#endif
#ifndef GL_BLEND_SRC_RGB
#define GL_BLEND_SRC_RGB 0x80C9
#endif
#ifndef GL_CLAMP_TO_EDGE
#define GL_CLAMP_TO_EDGE 0x812F
#endif
#ifndef GL_COLOR_ATTACHMENT0
#define GL_COLOR_ATTACHMENT0 0x8CE0
#endif
#ifndef GL_COMPILE_STATUS
#define GL_COMPILE_STATUS 0x8B81
#endif
#ifndef GL_CURRENT_PROGRAM
#define GL_CURRENT_PROGRAM 0x8B8D
#endif
#ifndef GL_DRAW_FRAMEBUFFER
#define GL_DRAW_FRAMEBUFFER 0x8CA9
#endif
#ifndef GL_ELEMENT_ARRAY_BUFFER
#define GL_ELEMENT_ARRAY_BUFFER 0x8893
#endif
#ifndef GL_ELEMENT_ARRAY_BUFFER_BINDING
#define GL_ELEMENT_ARRAY_BUFFER_BINDING 0x8895
#endif
#ifndef GL_FRAGMENT_SHADER
#define GL_FRAGMENT_SHADER 0x8B30
#endif
#ifndef GL_FRAMEBUFFER
#define GL_FRAMEBUFFER 0x8D40
#endif
#ifndef GL_FRAMEBUFFER_BINDING
#define GL_FRAMEBUFFER_BINDING 0x8CA6
#endif
#ifndef GL_FRAMEBUFFER_COMPLETE
#define GL_FRAMEBUFFER_COMPLETE 0x8CD5
#endif
#ifndef GL_INFO_LOG_LENGTH
#define GL_INFO_LOG_LENGTH 0x8B84
#endif
#ifndef GL_LINK_STATUS
#define GL_LINK_STATUS 0x8B82
#endif
#ifndef GL_READ_FRAMEBUFFER
#define GL_READ_FRAMEBUFFER 0x8CA8
#endif
#ifndef GL_RENDERBUFFER
#define GL_RENDERBUFFER 0x8D41
#endif
#ifndef GL_TEXTURE0
#define GL_TEXTURE0 0x84C0
#endif
#ifndef GL_TEXTURE1
#define GL_TEXTURE1 0x84C1
#endif
#ifndef GL_TEXTURE2
#define GL_TEXTURE2 0x84C2
#endif
#ifndef GL_TEXTURE_MAX_ANISOTROPY_EXT
#define GL_TEXTURE_MAX_ANISOTROPY_EXT 0x84FE
#endif
#ifndef GL_VALIDATE_STATUS
#define GL_VALIDATE_STATUS 0x8B83
#endif
#ifndef GL_VERTEX_ATTRIB_ARRAY_ENABLED
#define GL_VERTEX_ATTRIB_ARRAY_ENABLED 0x8622
#endif
#ifndef GL_VERTEX_SHADER
#define GL_VERTEX_SHADER 0x8B31
#endif

// Function pointer typedefs.
typedef void (APIENTRY *MEAPET_PFNGLACTIVETEXTUREPROC)(GLenum texture);
typedef void (APIENTRY *MEAPET_PFNGLATTACHSHADERPROC)(GLuint program, GLuint shader);
typedef void (APIENTRY *MEAPET_PFNGLBINDBUFFERPROC)(GLenum target, GLuint buffer);
typedef void (APIENTRY *MEAPET_PFNGLBINDFRAMEBUFFERPROC)(GLenum target, GLuint framebuffer);
typedef void (APIENTRY *MEAPET_PFNGLBINDRENDERBUFFERPROC)(GLenum target, GLuint renderbuffer);
typedef void (APIENTRY *MEAPET_PFNGLBLENDFUNCSEPARATEPROC)(GLenum sfactorRGB, GLenum dfactorRGB, GLenum sfactorAlpha, GLenum dfactorAlpha);
typedef void (APIENTRY *MEAPET_PFNGLBLITFRAMEBUFFERPROC)(GLint srcX0, GLint srcY0, GLint srcX1, GLint srcY1, GLint dstX0, GLint dstY0, GLint dstX1, GLint dstY1, GLbitfield mask, GLenum filter);
typedef GLenum (APIENTRY *MEAPET_PFNGLCHECKFRAMEBUFFERSTATUSPROC)(GLenum target);
typedef void (APIENTRY *MEAPET_PFNGLCOMPILESHADERPROC)(GLuint shader);
typedef GLuint (APIENTRY *MEAPET_PFNGLCREATEPROGRAMPROC)(void);
typedef GLuint (APIENTRY *MEAPET_PFNGLCREATESHADERPROC)(GLenum type);
typedef void (APIENTRY *MEAPET_PFNGLDELETEFRAMEBUFFERSPROC)(GLsizei n, const GLuint* framebuffers);
typedef void (APIENTRY *MEAPET_PFNGLDELETEPROGRAMPROC)(GLuint program);
typedef void (APIENTRY *MEAPET_PFNGLDELETERENDERBUFFERSPROC)(GLsizei n, const GLuint* renderbuffers);
typedef void (APIENTRY *MEAPET_PFNGLDELETESHADERPROC)(GLuint shader);
typedef void (APIENTRY *MEAPET_PFNGLDETACHSHADERPROC)(GLuint program, GLuint shader);
typedef void (APIENTRY *MEAPET_PFNGLDISABLEVERTEXATTRIBARRAYPROC)(GLuint index);
typedef void (APIENTRY *MEAPET_PFNGLENABLEVERTEXATTRIBARRAYPROC)(GLuint index);
typedef void (APIENTRY *MEAPET_PFNGLFRAMEBUFFERRENDERBUFFERPROC)(GLenum target, GLenum attachment, GLenum renderbuffertarget, GLuint renderbuffer);
typedef void (APIENTRY *MEAPET_PFNGLFRAMEBUFFERTEXTURE2DPROC)(GLenum target, GLenum attachment, GLenum textarget, GLuint texture, GLint level);
typedef void (APIENTRY *MEAPET_PFNGLGENERATEMIPMAPPROC)(GLenum target);
typedef void (APIENTRY *MEAPET_PFNGLGENFRAMEBUFFERSPROC)(GLsizei n, GLuint* framebuffers);
typedef void (APIENTRY *MEAPET_PFNGLGENRENDERBUFFERSPROC)(GLsizei n, GLuint* renderbuffers);
typedef GLint (APIENTRY *MEAPET_PFNGLGETATTRIBLOCATIONPROC)(GLuint program, const GLchar* name);
typedef void (APIENTRY *MEAPET_PFNGLGETPROGRAMINFOLOGPROC)(GLuint program, GLsizei bufSize, GLsizei* length, GLchar* infoLog);
typedef void (APIENTRY *MEAPET_PFNGLGETPROGRAMIVPROC)(GLuint program, GLenum pname, GLint* params);
typedef void (APIENTRY *MEAPET_PFNGLGETSHADERINFOLOGPROC)(GLuint shader, GLsizei bufSize, GLsizei* length, GLchar* infoLog);
typedef void (APIENTRY *MEAPET_PFNGLGETSHADERIVPROC)(GLuint shader, GLenum pname, GLint* params);
typedef GLint (APIENTRY *MEAPET_PFNGLGETUNIFORMLOCATIONPROC)(GLuint program, const GLchar* name);
typedef void (APIENTRY *MEAPET_PFNGLGETVERTEXATTRIBIVPROC)(GLuint index, GLenum pname, GLint* params);
typedef void (APIENTRY *MEAPET_PFNGLLINKPROGRAMPROC)(GLuint program);
typedef void (APIENTRY *MEAPET_PFNGLRENDERBUFFERSTORAGEPROC)(GLenum target, GLenum internalformat, GLsizei width, GLsizei height);
typedef void (APIENTRY *MEAPET_PFNGLSHADERSOURCEPROC)(GLuint shader, GLsizei count, const GLchar* const* string, const GLint* length);
typedef void (APIENTRY *MEAPET_PFNGLTEXTUREBARRIERPROC)(void);
typedef void (APIENTRY *MEAPET_PFNGLUNIFORM1FPROC)(GLint location, GLfloat v0);
typedef void (APIENTRY *MEAPET_PFNGLUNIFORM1IPROC)(GLint location, GLint v0);
typedef void (APIENTRY *MEAPET_PFNGLUNIFORM4FPROC)(GLint location, GLfloat v0, GLfloat v1, GLfloat v2, GLfloat v3);
typedef void (APIENTRY *MEAPET_PFNGLUNIFORMMATRIX4FVPROC)(GLint location, GLsizei count, GLboolean transpose, const GLfloat* value);
typedef void (APIENTRY *MEAPET_PFNGLUSEPROGRAMPROC)(GLuint program);
typedef void (APIENTRY *MEAPET_PFNGLVALIDATEPROGRAMPROC)(GLuint program);
typedef void (APIENTRY *MEAPET_PFNGLVERTEXATTRIBPOINTERPROC)(GLuint index, GLint size, GLenum type, GLboolean normalized, GLsizei stride, const void* pointer);

#ifdef __cplusplus
extern "C" {
#endif

extern MEAPET_PFNGLACTIVETEXTUREPROC __meapet_glActiveTexture;
extern MEAPET_PFNGLATTACHSHADERPROC __meapet_glAttachShader;
extern MEAPET_PFNGLBINDBUFFERPROC __meapet_glBindBuffer;
extern MEAPET_PFNGLBINDFRAMEBUFFERPROC __meapet_glBindFramebuffer;
extern MEAPET_PFNGLBINDRENDERBUFFERPROC __meapet_glBindRenderbuffer;
extern MEAPET_PFNGLBLENDFUNCSEPARATEPROC __meapet_glBlendFuncSeparate;
extern MEAPET_PFNGLBLITFRAMEBUFFERPROC __meapet_glBlitFramebuffer;
extern MEAPET_PFNGLCHECKFRAMEBUFFERSTATUSPROC __meapet_glCheckFramebufferStatus;
extern MEAPET_PFNGLCOMPILESHADERPROC __meapet_glCompileShader;
extern MEAPET_PFNGLCREATEPROGRAMPROC __meapet_glCreateProgram;
extern MEAPET_PFNGLCREATESHADERPROC __meapet_glCreateShader;
extern MEAPET_PFNGLDELETEFRAMEBUFFERSPROC __meapet_glDeleteFramebuffers;
extern MEAPET_PFNGLDELETEPROGRAMPROC __meapet_glDeleteProgram;
extern MEAPET_PFNGLDELETERENDERBUFFERSPROC __meapet_glDeleteRenderbuffers;
extern MEAPET_PFNGLDELETESHADERPROC __meapet_glDeleteShader;
extern MEAPET_PFNGLDETACHSHADERPROC __meapet_glDetachShader;
extern MEAPET_PFNGLDISABLEVERTEXATTRIBARRAYPROC __meapet_glDisableVertexAttribArray;
extern MEAPET_PFNGLENABLEVERTEXATTRIBARRAYPROC __meapet_glEnableVertexAttribArray;
extern MEAPET_PFNGLFRAMEBUFFERRENDERBUFFERPROC __meapet_glFramebufferRenderbuffer;
extern MEAPET_PFNGLFRAMEBUFFERTEXTURE2DPROC __meapet_glFramebufferTexture2D;
extern MEAPET_PFNGLGENERATEMIPMAPPROC __meapet_glGenerateMipmap;
extern MEAPET_PFNGLGENFRAMEBUFFERSPROC __meapet_glGenFramebuffers;
extern MEAPET_PFNGLGENRENDERBUFFERSPROC __meapet_glGenRenderbuffers;
extern MEAPET_PFNGLGETATTRIBLOCATIONPROC __meapet_glGetAttribLocation;
extern MEAPET_PFNGLGETPROGRAMINFOLOGPROC __meapet_glGetProgramInfoLog;
extern MEAPET_PFNGLGETPROGRAMIVPROC __meapet_glGetProgramiv;
extern MEAPET_PFNGLGETSHADERINFOLOGPROC __meapet_glGetShaderInfoLog;
extern MEAPET_PFNGLGETSHADERIVPROC __meapet_glGetShaderiv;
extern MEAPET_PFNGLGETUNIFORMLOCATIONPROC __meapet_glGetUniformLocation;
extern MEAPET_PFNGLGETVERTEXATTRIBIVPROC __meapet_glGetVertexAttribiv;
extern MEAPET_PFNGLLINKPROGRAMPROC __meapet_glLinkProgram;
extern MEAPET_PFNGLRENDERBUFFERSTORAGEPROC __meapet_glRenderbufferStorage;
extern MEAPET_PFNGLSHADERSOURCEPROC __meapet_glShaderSource;
extern MEAPET_PFNGLTEXTUREBARRIERPROC __meapet_glTextureBarrier;
extern MEAPET_PFNGLUNIFORM1FPROC __meapet_glUniform1f;
extern MEAPET_PFNGLUNIFORM1IPROC __meapet_glUniform1i;
extern MEAPET_PFNGLUNIFORM4FPROC __meapet_glUniform4f;
extern MEAPET_PFNGLUNIFORMMATRIX4FVPROC __meapet_glUniformMatrix4fv;
extern MEAPET_PFNGLUSEPROGRAMPROC __meapet_glUseProgram;
extern MEAPET_PFNGLVALIDATEPROGRAMPROC __meapet_glValidateProgram;
extern MEAPET_PFNGLVERTEXATTRIBPOINTERPROC __meapet_glVertexAttribPointer;

extern unsigned char __meapet_has_texture_barrier;

int meapet_gl_load_functions(char* err_buf, size_t err_buf_len);

#ifdef __cplusplus
}
#endif

#define glActiveTexture __meapet_glActiveTexture
#define glAttachShader __meapet_glAttachShader
#define glBindBuffer __meapet_glBindBuffer
#define glBindFramebuffer __meapet_glBindFramebuffer
#define glBindRenderbuffer __meapet_glBindRenderbuffer
#define glBlendFuncSeparate __meapet_glBlendFuncSeparate
#define glBlitFramebuffer __meapet_glBlitFramebuffer
#define glCheckFramebufferStatus __meapet_glCheckFramebufferStatus
#define glCompileShader __meapet_glCompileShader
#define glCreateProgram __meapet_glCreateProgram
#define glCreateShader __meapet_glCreateShader
#define glDeleteFramebuffers __meapet_glDeleteFramebuffers
#define glDeleteProgram __meapet_glDeleteProgram
#define glDeleteRenderbuffers __meapet_glDeleteRenderbuffers
#define glDeleteShader __meapet_glDeleteShader
#define glDetachShader __meapet_glDetachShader
#define glDisableVertexAttribArray __meapet_glDisableVertexAttribArray
#define glEnableVertexAttribArray __meapet_glEnableVertexAttribArray
#define glFramebufferRenderbuffer __meapet_glFramebufferRenderbuffer
#define glFramebufferTexture2D __meapet_glFramebufferTexture2D
#define glGenerateMipmap __meapet_glGenerateMipmap
#define glGenFramebuffers __meapet_glGenFramebuffers
#define glGenRenderbuffers __meapet_glGenRenderbuffers
#define glGetAttribLocation __meapet_glGetAttribLocation
#define glGetProgramInfoLog __meapet_glGetProgramInfoLog
#define glGetProgramiv __meapet_glGetProgramiv
#define glGetShaderInfoLog __meapet_glGetShaderInfoLog
#define glGetShaderiv __meapet_glGetShaderiv
#define glGetUniformLocation __meapet_glGetUniformLocation
#define glGetVertexAttribiv __meapet_glGetVertexAttribiv
#define glLinkProgram __meapet_glLinkProgram
#define glRenderbufferStorage __meapet_glRenderbufferStorage
#define glShaderSource __meapet_glShaderSource
#define glTextureBarrier __meapet_glTextureBarrier
#define glUniform1f __meapet_glUniform1f
#define glUniform1i __meapet_glUniform1i
#define glUniform4f __meapet_glUniform4f
#define glUniformMatrix4fv __meapet_glUniformMatrix4fv
#define glUseProgram __meapet_glUseProgram
#define glValidateProgram __meapet_glValidateProgram
#define glVertexAttribPointer __meapet_glVertexAttribPointer

#define GLEW_ARB_texture_barrier (__meapet_has_texture_barrier)
#define GLEW_NV_texture_barrier (0)
